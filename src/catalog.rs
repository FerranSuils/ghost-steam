use anyhow::{Context, Result};
use serde::Deserialize;

/// Ficheros TOML del catálogo embebidos en el binario en tiempo de compilación.
const EMBEDDED_TOMLS: &[&str] = &[include_str!("../catalog/752580.toml")];

/// Entrada de un juego dentro del catálogo embebido (`catalog/*.toml`).
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct GameEntry {
    /// AppID de Steam del juego.
    pub appid: u32,
    /// Nombre legible del juego.
    pub name: String,
    /// URL desde la que descargar el instalador.
    pub download_url: String,
    /// Hash SHA256 esperado del instalador (hexadecimal, 64 caracteres).
    pub sha256: String,
    /// Nombre de fichero local para guardar el instalador (opcional).
    #[serde(default)]
    pub installer_name: Option<String>,
    /// Carpeta remota específica en Windows (opcional).
    #[serde(default)]
    pub remote_dir: Option<String>,
}

impl GameEntry {
    /// Devuelve el nombre de fichero del instalador. Si no se definió en el TOML,
    /// intenta extraerlo del último segmento de `download_url`.
    pub fn resolved_installer_name(&self) -> String {
        if let Some(name) = &self.installer_name {
            if !name.trim().is_empty() {
                return name.trim().to_string();
            }
        }
        self.download_url
            .rsplit('/')
            .next()
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string())
            .unwrap_or_else(|| format!("{}-setup.exe", self.appid))
    }

    /// Indica si la URL de descarga sigue siendo un marcador placeholder (TODO).
    pub fn is_placeholder_url(&self) -> bool {
        self.download_url.contains("example.invalid") || self.download_url.contains("TODO")
    }
}

/// Parsea una entrada individual del catálogo desde texto TOML.
pub fn parse_entry(raw: &str) -> Result<GameEntry> {
    let entry: GameEntry =
        toml::from_str(raw).context("error parseando entrada TOML del catálogo")?;
    Ok(entry)
}

/// Carga todas las entradas del catálogo embebidas en el binario.
pub fn embedded_catalog() -> Result<Vec<GameEntry>> {
    EMBEDDED_TOMLS.iter().map(|raw| parse_entry(raw)).collect()
}

/// Busca un juego en el catálogo embebido por AppID numérico o por nombre
/// (coincidencia exacta o subcadena sin distinguir mayúsculas/minúsculas).
pub fn find_game(query: &str) -> Result<Option<GameEntry>> {
    let catalog = embedded_catalog()?;
    let trimmed = query.trim();

    if let Ok(appid) = trimmed.parse::<u32>() {
        return Ok(catalog.into_iter().find(|g| g.appid == appid));
    }

    let needle = trimmed.to_lowercase();
    if let Some(exact) = catalog.iter().find(|g| g.name.to_lowercase() == needle) {
        return Ok(Some(exact.clone()));
    }

    Ok(catalog
        .into_iter()
        .find(|g| g.name.to_lowercase().contains(&needle)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_valid_entry() {
        let raw = r#"
            appid = 12345
            name = "Juego de Prueba"
            download_url = "https://example.org/setup.exe"
            sha256 = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        "#;
        let entry = parse_entry(raw).expect("debe parsear un TOML válido");
        assert_eq!(entry.appid, 12345);
        assert_eq!(entry.name, "Juego de Prueba");
        assert_eq!(entry.resolved_installer_name(), "setup.exe");
        assert!(!entry.is_placeholder_url());
    }

    #[test]
    fn parse_invalid_entry_fails() {
        let raw = r#"
            appid = "no-es-un-numero"
            name = "Roto"
        "#;
        assert!(parse_entry(raw).is_err());
    }

    #[test]
    fn embedded_catalog_contains_imperivm() {
        let catalog = embedded_catalog().expect("el catálogo embebido debe ser válido");
        assert!(!catalog.is_empty());
        let game = catalog
            .iter()
            .find(|g| g.appid == 752580)
            .expect("Imperivm RTC HD (752580) debe estar en el catálogo");
        assert!(game.name.contains("Imperivm RTC"));
        assert_eq!(game.sha256.len(), 64);
    }

    #[test]
    fn imperivm_entry_has_real_download_url_and_sha256() {
        let game = find_game("752580")
            .unwrap()
            .expect("Imperivm RTC HD (752580) debe estar en el catálogo");
        // URL real: release v1.0.0 del repo público FerranSuils/ghost-steam.
        assert!(
            !game.is_placeholder_url(),
            "la URL de descarga no debe ser un marcador TODO/example.invalid"
        );
        assert!(game.download_url.starts_with("https://"));
        // SHA256 real del instalador (game.zip subido al release v1.0.0).
        assert_eq!(
            game.sha256, "bbea56c6e6049d4a2d9b9d79fc9e426a72fc21740562ba33e4c4010fd50c0210",
            "el sha256 del catálogo debe coincidir con el del instalador publicado"
        );
        assert_eq!(game.resolved_installer_name(), "imperivm-rtc-hd-v1.0.zip");
    }

    #[test]
    fn find_game_by_appid_and_name() {
        let by_id = find_game("752580")
            .unwrap()
            .expect("debe encontrar por appid");
        assert_eq!(by_id.appid, 752580);

        let by_exact = find_game("imperivm rtc - hd edition \"great battles of rome\"")
            .unwrap()
            .expect("debe encontrar por nombre exacto sin distinguir mayúsculas");
        assert_eq!(by_exact.appid, 752580);

        let by_partial = find_game("imperivm")
            .unwrap()
            .expect("debe encontrar por nombre parcial");
        assert_eq!(by_partial.appid, 752580);

        assert!(find_game("99999999").unwrap().is_none());
        assert!(find_game("juego-inexistente").unwrap().is_none());
    }
}
