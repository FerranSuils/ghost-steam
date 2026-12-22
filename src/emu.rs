use std::path::{Path, PathBuf};

use anyhow::Result;

use crate::appid::{detect_appid_in, write_steam_appid, AppId};
use crate::config::Config;

/// Artefactos generados por la emulación.
#[derive(Debug)]
pub struct EmuArtifacts {
    pub config_ini: Option<PathBuf>,
    pub steam_appid_txt: Option<PathBuf>,
}

/// Prepara los ficheros necesarios para que un juego "encuentre" Steam:
/// - `steam_appid.txt` con el AppID.
/// - `steam_emu.ini` con la configuración de emulación.
///
/// No genera `steam_api64.dll`: la DLL real se obtiene de la instalación
/// legítima de Steam (Estrategia A). No ejecuta el juego: sólo deja el
/// entorno listo.
pub fn prepare_emulation(cfg: &Config) -> Result<EmuArtifacts> {
    let mut artifacts = EmuArtifacts {
        config_ini: None,
        steam_appid_txt: None,
    };

    if let Some(dir) = &cfg.game_dir {
        // steam_appid.txt
        let appid_path = write_steam_appid(dir, AppId::new(cfg.appid))?;
        artifacts.steam_appid_txt = Some(appid_path);

        // steam_emu.ini
        let ini_path = cfg.write_ini()?;
        artifacts.config_ini = Some(ini_path);
    }

    Ok(artifacts)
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
