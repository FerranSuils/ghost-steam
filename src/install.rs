use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use anyhow::{anyhow, Context, Result};
use sha2::{Digest, Sha256};

use crate::catalog::GameEntry;
use crate::config::Config;
use crate::emu::{prepare_emulation, EmuArtifacts};

/// Alias SSH por defecto para la torre Windows (`ferri@192.168.1.17`).
pub const DEFAULT_SSH_HOST: &str = "torre";

/// Usuario Windows remoto por defecto en la torre.
pub const DEFAULT_REMOTE_USER: &str = "ferri";

/// Carpeta base remota en Windows donde instalar/subir los juegos.
pub const DEFAULT_REMOTE_BASE_DIR: &str = "C:/Users/ferri/Games";

/// Opciones de ejecución para el instalador remoto.
#[derive(Debug, Clone)]
pub struct InstallOptions {
    /// Alias SSH o `usuario@host` del destino Windows.
    pub ssh_host: String,
    /// Carpeta remota en Windows (usa barras `/`, compatible con OpenSSH/PowerShell).
    pub remote_dir: String,
    /// Carpeta local donde guardar descargas y artefactos generados.
    pub cache_dir: PathBuf,
    /// Si es true, omite descarga y verificación SHA256 del instalador.
    pub skip_download: bool,
    /// Si es true, omite la subida por SSH/SCP.
    pub skip_upload: bool,
    /// Si es true, genera también un stub vacío de `steam_api64`.
    pub with_stub: bool,
}

impl InstallOptions {
    /// Construye opciones por defecto para un juego dado del catálogo.
    pub fn for_game(game: &GameEntry) -> Self {
        let remote_dir = game
            .remote_dir
            .clone()
            .unwrap_or_else(|| format!("{DEFAULT_REMOTE_BASE_DIR}/{}", game.appid));
        Self {
            ssh_host: DEFAULT_SSH_HOST.to_string(),
            remote_dir,
            cache_dir: default_cache_dir(),
            skip_download: false,
            skip_upload: false,
            with_stub: false,
        }
    }
}

/// Resultado de ejecutar `install_game`.
#[derive(Debug)]
pub struct InstallReport {
    pub game: GameEntry,
    pub installer_path: Option<PathBuf>,
    pub artifacts: EmuArtifacts,
    pub uploaded_files: Vec<PathBuf>,
    pub ssh_host: String,
    pub remote_dir: String,
}

/// Devuelve la carpeta de caché local por defecto (`$XDG_CACHE_HOME/ghost-steam`
/// o `$HOME/.cache/ghost-steam`).
pub fn default_cache_dir() -> PathBuf {
    if let Ok(xdg) = std::env::var("XDG_CACHE_HOME") {
        if !xdg.trim().is_empty() {
            return PathBuf::from(xdg).join("ghost-steam");
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        if !home.trim().is_empty() {
            return PathBuf::from(home).join(".cache").join("ghost-steam");
        }
    }
    std::env::temp_dir().join("ghost-steam")
}

/// Calcula el digest SHA256 hexadecimal en minúsculas de un fichero local.
pub fn sha256_file(path: &Path) -> Result<String> {
    let mut file =
        File::open(path).with_context(|| format!("no se pudo abrir {} para SHA256", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];

    loop {
        let n = file
            .read(&mut buf)
            .with_context(|| format!("error leyendo {} para SHA256", path.display()))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }

    let digest = hasher.finalize();
    Ok(digest.iter().map(|b| format!("{b:02x}")).collect())
}

/// Verifica que el fichero en `path` coincide con el hash SHA256 esperado (insensible a mayúsculas).
pub fn verify_sha256(path: &Path, expected_hex: &str) -> Result<()> {
    let expected = expected_hex.trim().to_lowercase();
    if expected.len() != 64 || !expected.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(anyhow!(
            "SHA256 esperado inválido ({expected_hex:?}): se esperan 64 caracteres hexadecimales"
        ));
    }

    let actual = sha256_file(path)?;
    if actual != expected {
        return Err(anyhow!(
            "SHA256 no coincide para {}: esperado {expected}, obtenido {actual}",
            path.display()
        ));
    }
    Ok(())
}

/// Descarga un fichero desde `url` hacia `dest` si no existe localmente.
pub async fn download_file(url: &str, dest: &Path) -> Result<()> {
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("no se pudo crear directorio {}", parent.display()))?;
    }

    let client = reqwest::Client::builder()
        .user_agent("ghost-steam/0.1")
        .timeout(Duration::from_secs(300))
        .build()
        .context("no se pudo crear el cliente HTTP para descarga")?;

    let resp = client
        .get(url)
        .send()
        .await
        .with_context(|| format!("fallo descargando {url}"))?
        .error_for_status()
        .with_context(|| format!("respuesta HTTP de error descargando {url}"))?;

    let bytes = resp
        .bytes()
        .await
        .with_context(|| format!("error leyendo cuerpo de respuesta de {url}"))?;

    let tmp_path = dest.with_extension("part");
    fs::write(&tmp_path, &bytes)
        .with_context(|| format!("no se pudo escribir fichero temporal {}", tmp_path.display()))?;
    fs::rename(&tmp_path, dest)
        .with_context(|| format!("no se pudo mover {} a {}", tmp_path.display(), dest.display()))?;

    Ok(())
}

/// Crea el directorio remoto en Windows y sube `files` vía `ssh`/`scp`.
pub fn upload_artifacts_via_ssh(host: &str, remote_dir: &str, files: &[PathBuf]) -> Result<()> {
    if files.is_empty() {
        return Ok(());
    }

    // Escapa comillas simples para PowerShell en el comando remoto.
    let escaped_dir = remote_dir.replace('\'', "''");
    let mkdir_cmd = format!(
        "powershell -NoProfile -Command \"New-Item -ItemType Directory -Force -Path '{escaped_dir}' | Out-Null\""
    );

    let mkdir_status = Command::new("ssh")
        .arg(host)
        .arg(&mkdir_cmd)
        .status()
        .with_context(|| format!("no se pudo ejecutar ssh hacia {host}"))?;

    if !mkdir_status.success() {
        return Err(anyhow!(
            "ssh falló creando la carpeta remota '{remote_dir}' en {host} (código: {mkdir_status})"
        ));
    }

    let normalized_remote = remote_dir.trim_end_matches('/');
    let target = format!("{host}:{normalized_remote}/");

    let mut scp = Command::new("scp");
    for file in files {
        scp.arg(file);
    }
    scp.arg(&target);

    let scp_status = scp
        .status()
        .with_context(|| format!("no se pudo ejecutar scp hacia {target}"))?;

    if !scp_status.success() {
        return Err(anyhow!(
            "scp falló subiendo {} fichero(s) a {target} (código: {scp_status})",
            files.len()
        ));
    }

    Ok(())
}

/// Ejecuta el flujo completo de instalación para un juego del catálogo:
/// (a) descarga el instalador si falta,
/// (b) verifica su SHA256,
/// (c) genera los artefactos de emulación (`steam_appid.txt`, `steam_emu.ini`, stub opcional),
/// (d) sube artefactos (e instalador) a la máquina Windows remota vía SSH/SCP.
pub async fn install_game(game: &GameEntry, opts: &InstallOptions) -> Result<InstallReport> {
    let game_cache = opts.cache_dir.join(game.appid.to_string());
    let artifacts_dir = game_cache.join("artifacts");
    fs::create_dir_all(&artifacts_dir).with_context(|| {
        format!(
            "no se pudo crear el directorio de artefactos {}",
            artifacts_dir.display()
        )
    })?;

    // (a) + (b) Descarga condicional y verificación SHA256
    let installer_path = if opts.skip_download {
        None
    } else {
        if game.is_placeholder_url() {
            return Err(anyhow!(
                "el juego '{}' (appid {}) aún tiene una URL placeholder en catalog/{}.toml; actualiza download_url y sha256 o usa --skip-download",
                game.name,
                game.appid,
                game.appid
            ));
        }

        let installer = game_cache.join(game.resolved_installer_name());
        if !installer.exists() {
            download_file(&game.download_url, &installer).await?;
        }
        verify_sha256(&installer, &game.sha256)?;
        Some(installer)
    };

    // (c) Artefactos de emulación mediante la lógica existente en emu.rs/appid.rs
    let mut cfg = Config::new(game.appid);
    cfg.name = game.name.clone();
    cfg.game_dir = Some(artifacts_dir);
    let artifacts = prepare_emulation(&cfg, opts.with_stub)?;

    let mut to_upload = Vec::new();
    if let Some(ref p) = artifacts.steam_appid_txt {
        to_upload.push(p.clone());
    }
    if let Some(ref p) = artifacts.config_ini {
        to_upload.push(p.clone());
    }
    if let Some(ref p) = artifacts.steam_api_stub {
        to_upload.push(p.clone());
    }
    if let Some(ref p) = installer_path {
        to_upload.push(p.clone());
    }

    // (d) Subida por SSH/SCP al destino Windows
    let uploaded_files = if opts.skip_upload {
        Vec::new()
    } else {
        upload_artifacts_via_ssh(&opts.ssh_host, &opts.remote_dir, &to_upload)?;
        to_upload
    };

    Ok(InstallReport {
        game: game.clone(),
        installer_path,
        artifacts,
        uploaded_files,
        ssh_host: opts.ssh_host.clone(),
        remote_dir: opts.remote_dir.clone(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn unique_temp_file(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("ghost-steam-test-{label}-{nanos}.bin"))
    }

    #[test]
    fn sha256_empty_file_matches_known_digest() {
        let path = unique_temp_file("empty");
        fs::write(&path, b"").unwrap();
        let digest = sha256_file(&path).unwrap();
        let _ = fs::remove_file(&path);
        assert_eq!(
            digest,
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
    }

    #[test]
    fn verify_sha256_accepts_matching_hash_and_rejects_mismatch() {
        let path = unique_temp_file("abc");
        fs::write(&path, b"abc").unwrap();

        let lower = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        let upper = "BA7816BF8F01CFEA414140DE5DAE2223B00361A396177A9CB410FF61F20015AD";
        let wrong = "0000000000000000000000000000000000000000000000000000000000000000";

        assert!(verify_sha256(&path, lower).is_ok());
        assert!(verify_sha256(&path, upper).is_ok());
        assert!(verify_sha256(&path, wrong).is_err());

        let _ = fs::remove_file(&path);
    }
}
