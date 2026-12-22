use std::fs;
use std::path::PathBuf;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

/// Configuración de la emulación de Steam para un juego.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    /// AppID del juego que se va a "hacer pasar" por legítimo.
    pub appid: u32,
    /// Nombre amigable del juego (para el log / metadatos).
    #[serde(default)]
    pub name: String,
    /// Si es true, la emulación finge que hay conexión a los servidores de Steam.
    #[serde(default)]
    pub online: bool,
    /// Carpeta donde se escriben los artefactos de emulación.
    #[serde(default)]
    pub game_dir: Option<PathBuf>,
    /// Ruta a un steam_api(.dll/.so) real o de emulación a usar como sustituto.
    #[serde(default)]
    pub steam_api_path: Option<PathBuf>,
}

impl Config {
    pub fn new(appid: u32) -> Self {
        Self {
            appid,
            name: String::new(),
            online: true,
            game_dir: None,
            steam_api_path: None,
        }
    }

    /// Serializa la configuración en formato INI sencillo, legible por humanos
    /// y compatible con el estilo de los emuladores tipo Goldberg/CreamAPI.
    pub fn to_ini(&self) -> String {
        let mut out = String::new();
        out.push_str("[Steam]\n");
        out.push_str(&format!("appid={}\n", self.appid));
        if !self.name.is_empty() {
            out.push_str(&format!("name={}\n", self.name));
        }
        out.push_str(&format!("online={}\n", self.online));
        if let Some(dir) = &self.game_dir {
            out.push_str(&format!("game_dir={}\n", dir.display()));
        }
        if let Some(api) = &self.steam_api_path {
            out.push_str(&format!("steam_api={}\n", api.display()));
        }
        out
    }

    /// Escribe la configuración en `<game_dir>/steam_emu.ini`.
    pub fn write_ini(&self) -> Result<PathBuf> {
        let dir = self
            .game_dir
            .clone()
            .unwrap_or_else(|| PathBuf::from("."));
        fs::create_dir_all(&dir).with_context(|| format!("no se pudo crear {}", dir.display()))?;
        let path = dir.join("steam_emu.ini");
        fs::write(&path, self.to_ini()).with_context(|| format!("no se pudo escribir {}", path.display()))?;
        Ok(path)
    }
}