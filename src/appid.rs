use std::fs;
use std::path::Path;

use anyhow::{Context, Result};

/// Un AppID de Steam resuelto desde el juego o desde el usuario.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AppId(pub u32);

impl AppId {
    pub fn new(value: u32) -> Self {
        Self(value)
    }

    pub fn value(self) -> u32 {
        self.0
    }
}

/// Escribe el fichero `steam_appid.txt` en `dir`. Muchas emulaciones lo usan
/// para saber a qué juego "pertenecen" los archivos sin consultar Steam.
pub fn write_steam_appid(dir: &Path, app: AppId) -> Result<std::path::PathBuf> {
    fs::create_dir_all(dir).with_context(|| format!("no se pudo crear {}", dir.display()))?;
    let path = dir.join("steam_appid.txt");
    fs::write(&path, app.value().to_string())
        .with_context(|| format!("no se pudo escribir {}", path.display()))?;
    Ok(path)
}

/// Lee el AppID desde `steam_appid.txt` si existe en `dir`.
pub fn read_steam_appid(dir: &Path) -> Result<Option<AppId>> {
    let path = dir.join("steam_appid.txt");
    if !path.exists() {
        return Ok(None);
    }
    let raw =
        fs::read_to_string(&path).with_context(|| format!("no se pudo leer {}", path.display()))?;
    let trimmed = raw.trim();
    let value: u32 = trimmed
        .parse()
        .with_context(|| format!("steam_appid.txt contiene un valor no numérico: {trimmed:?}"))?;
    Ok(Some(AppId::new(value)))
}

/// Busca un AppID en el directorio del juego: primero `steam_appid.txt`,
/// luego cualquier fichero `*.steam_appid` y por último `steam_api.ini`.
pub fn detect_appid_in(dir: &Path) -> Result<Option<AppId>> {
    if let Some(app) = read_steam_appid(dir)? {
        return Ok(Some(app));
    }

    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.ends_with(".steam_appid") {
                if let Ok(raw) = fs::read_to_string(entry.path()) {
                    if let Ok(value) = raw.trim().parse::<u32>() {
                        return Ok(Some(AppId::new(value)));
                    }
                }
            }
        }
    }

    Ok(None)
}
