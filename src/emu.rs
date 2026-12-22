use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use crate::appid::{detect_appid_in, write_steam_appid, AppId};
use crate::config::Config;

/// Artefactos generados por la emulación.
#[derive(Debug)]
pub struct EmuArtifacts {
    pub config_ini: Option<PathBuf>,
    pub steam_appid_txt: Option<PathBuf>,
    pub steam_api_stub: Option<PathBuf>,
}

/// Prepara los ficheros necesarios para que un juego "encuentre" Steam:
/// - `steam_appid.txt` con el AppID.
/// - `steam_emu.ini` con la configuración de emulación.
/// - Un stub `steam_api` vacío si se pide (`write_stub`).
///
/// No ejecuta el juego: sólo deja el entorno listo.
pub fn prepare_emulation(cfg: &Config, write_stub: bool) -> Result<EmuArtifacts> {
    let mut artifacts = EmuArtifacts {
        config_ini: None,
        steam_appid_txt: None,
        steam_api_stub: None,
    };

    if let Some(dir) = &cfg.game_dir {
        // steam_appid.txt
        let appid_path = write_steam_appid(dir, AppId::new(cfg.appid))?;
        artifacts.steam_appid_txt = Some(appid_path);

        // steam_emu.ini
        let ini_path = cfg.write_ini()?;
        artifacts.config_ini = Some(ini_path);

        // Stub steam_api opcional (Linux .so / Windows .dll vacío).
        if write_stub {
            let stub = write_steam_api_stub(dir)?;
            artifacts.steam_api_stub = Some(stub);
        }
    }

    Ok(artifacts)
}

/// Escribe un stub mínimo `steam_api64.so` (Linux) o `steam_api64.dll` (Windows)
/// vacío. Sirve como punto de anclaje para que el juego cargue nuestra librería.
pub fn write_steam_api_stub(dir: &Path) -> Result<PathBuf> {
    fs::create_dir_all(dir)?;
    #[cfg(target_os = "windows")]
    let name = "steam_api64.dll";
    #[cfg(not(target_os = "windows"))]
    let name = "steam_api64.so";

    let path = dir.join(name);
    // Stub mínimo: sólo creamos el fichero. Un emulador real lo reemplazaría.
    fs::write(&path, b"").with_context(|| format!("no se pudo escribir {}", path.display()))?;
    Ok(path)
}

/// Resumen legible de qué se detectó/preparó en un directorio de juego.
pub fn summarize(dir: &Path) -> Result<String> {
    let appid = detect_appid_in(dir)?;
    let mut out = String::new();
    match appid {
        Some(a) => out.push_str(&format!("AppID detectado: {}\n", a.value())),
        None => out.push_str("No se encontró steam_appid.txt ni *.steam_appid.\n"),
    }
    let ini = dir.join("steam_emu.ini");
    if ini.exists() {
        out.push_str(&format!("Config de emulación: {}\n", ini.display()));
    }
    Ok(out)
}