use std::net::SocketAddr;
use std::time::Duration;

use anyhow::{anyhow, Context, Result};
use serde::Deserialize;
use tokio::net::UdpSocket;
use tokio::time::timeout;

const STEAM_API_BASE: &str = "https://api.steampowered.com";
const STORE_BASE: &str = "https://store.steampowered.com";

/// Número de jugadores online actuales de un juego (API pública, sin key).
pub async fn player_count(appid: u32) -> Result<u64> {
    let url =
        format!("{STEAM_API_BASE}/ISteamUserStats/GetNumberOfCurrentPlayers/v1?appid={appid}");
    let client = http_client()?;
    let resp: SteamPlayersResponse = client
        .get(&url)
        .send()
        .await
        .with_context(|| format!("fallo consultando {url}"))?
        .error_for_status()?
        .json()
        .await?;
    if resp.response.success.unwrap_or(1) != 1 {
        return Err(anyhow!("la API devolvió success=0 para appid {appid}"));
    }
    Ok(resp.response.player_count)
}

/// Información básica del producto desde la Store (API pública, sin key).
pub async fn product_info(appid: u32) -> Result<serde_json::Value> {
    let url = format!("{STORE_BASE}/api/appdetails?appids={appid}&l=spanish");
    let client = http_client()?;
    let value: serde_json::Value = client
        .get(&url)
        .send()
        .await
        .with_context(|| format!("fallo consultando {url}"))?
        .error_for_status()?
        .json()
        .await?;
    Ok(value)
}

pub(crate) fn http_client() -> Result<reqwest::Client> {
    http_client_builder()?
        .build()
        .context("no se pudo crear el cliente HTTP")
}

/// Builder del cliente HTTP con las opciones comunes (user-agent y timeout).
pub(crate) fn http_client_builder() -> Result<reqwest::ClientBuilder> {
    Ok(reqwest::Client::builder()
        .user_agent("ghost-steam/0.1")
        .timeout(Duration::from_secs(15)))
}

/// AppID por defecto del catálogo (Imperivm RTC HD).
pub const DEFAULT_APPID: u32 = 752580;

/// Resultado de la verificación de licencia de un AppID.
#[derive(Debug)]
pub struct LicenseInfo {
    /// true si Steam reconoce el juego y hay jugadores online.
    pub ok: bool,
    /// Jugadores online si la API los devuelve.
    pub players: Option<u64>,
}

/// Proxy ligero de verificación de licencia: comprueba que la API pública de
/// Steam reconoce el AppID (equivalente a "el juego existe y tiene servidores").
pub async fn license(appid: u32) -> Result<LicenseInfo> {
    license_with(&http_client()?, STEAM_API_BASE, appid).await
}

/// Versión testeable de `license`: cliente HTTP y base de API inyectables.
pub async fn license_with(
    client: &reqwest::Client,
    api_base: &str,
    appid: u32,
) -> Result<LicenseInfo> {
    let url = format!("{api_base}/ISteamUserStats/GetNumberOfCurrentPlayers/v1?appid={appid}");
    let resp: SteamPlayersResponse = client
        .get(&url)
        .send()
        .await
        .with_context(|| format!("fallo consultando la licencia de appid {appid}"))?
        .error_for_status()
        .with_context(|| format!("fallo consultando la licencia de appid {appid}"))?
        .json()
        .await?;
    Ok(LicenseInfo {
        ok: resp.response.success.unwrap_or(0) == 1,
        players: if resp.response.success.unwrap_or(0) == 1 {
            Some(resp.response.player_count)
        } else {
            None
        },
    })
}

#[derive(Debug, Deserialize)]
struct SteamPlayersResponse {
    response: PlayersInner,
}

#[derive(Debug, Deserialize)]
struct PlayersInner {
    player_count: u64,
    #[serde(default)]
    success: Option<u32>,
}

// ----- A2S_INFO: consulta real a un servidor Source -----

/// Información devuelta por un servidor Source al recibir una consulta A2S_INFO.
#[derive(Debug, Clone)]
pub struct ServerInfo {
    pub name: String,
    pub map: String,
    pub folder: String,
    pub game: String,
    pub app_id: u8,
    pub players: u8,
    pub max_players: u8,
    pub bots: u8,
    pub server_type: char,
    pub environment: char,
    pub visibility: u8,
    pub vac: u8,
    pub version: Option<String>,
}

/// Envía una consulta A2S_INFO a `addr` y devuelve la información del servidor.
/// `addr` debe ser el puerto de *query* (normalmente game_port + 1).
pub async fn a2s_info(addr: SocketAddr, query_timeout: Duration) -> Result<ServerInfo> {
    let socket = UdpSocket::bind("0.0.0.0:0")
        .await
        .context("no se pudo abrir el socket UDP")?;
    socket.connect(addr).await?;

    // Cabecera A2S: 0xFFFFFFFF + 'T' + "Source Engine Query\0"
    let mut packet: Vec<u8> = vec![0xFF, 0xFF, 0xFF, 0xFF];
    packet.push(b'T');
    packet.extend_from_slice(b"Source Engine Query\0");

    socket.send(&packet).await?;

    let mut buf = vec![0u8; 4096];
    let recv = timeout(query_timeout, socket.recv(&mut buf)).await;
    let n = match recv {
        Ok(r) => r.context("fallo recibiendo respuesta UDP")?,
        Err(_) => {
            return Err(anyhow!(
                "timeout consultando {addr} (puerto query cerrado o firewall)"
            ))
        }
    };

    parse_a2s_info(&buf[..n], addr)
}

fn parse_a2s_info(data: &[u8], addr: SocketAddr) -> Result<ServerInfo> {
    // Cabecera: 0xFFFFFFFF + 'I' (0x49)
    if data.len() < 6 {
        return Err(anyhow!("respuesta demasiado corta de {addr}"));
    }
    if data[0..4] != [0xFF, 0xFF, 0xFF, 0xFF] || data[4] != b'I' {
        return Err(anyhow!("respuesta no es A2S_INFO de {addr}"));
    }
    macro_rules! need {
        ($pos:expr, $n:expr) => {
            if data.len() < $pos + $n {
                return Err(anyhow!("respuesta incompleta de {addr}"));
            }
        };
    }

    let mut i = 5; // saltamos la cabecera

    let _protocol = data[i];
    i += 1;
    let name = read_string(data, &mut i)?;
    let map = read_string(data, &mut i)?;
    let folder = read_string(data, &mut i)?;
    let game = read_string(data, &mut i)?;

    need!(i, 11); // appid, players, max, bots, type, env, vis, vac + 3 reserved
    let app_id = data[i];
    i += 1;
    let players = data[i];
    i += 1;
    let max_players = data[i];
    i += 1;
    let bots = data[i];
    i += 1;
    let server_type = data[i] as char;
    i += 1;
    let environment = data[i] as char;
    i += 1;
    let visibility = data[i];
    i += 1;
    let vac = data[i];
    i += 1;
    i += 3; // campos reservados

    // Versión opcional (flag "VersionInfo" = 0x70 en el byte de pedazos)
    let mut version = None;
    if data.len() > i {
        // Saltamos edf_flags (1 byte) si hay más datos
        if data.len() > i + 1 {
            i += 1; // edf_flags
            if data.len() > i {
                version = Some(read_string(data, &mut i).unwrap_or_default());
            }
        }
    }

    Ok(ServerInfo {
        name,
        map,
        folder,
        game,
        app_id,
        players,
        max_players,
        bots,
        server_type,
        environment,
        visibility,
        vac,
        version,
    })
}

fn read_string(data: &[u8], i: &mut usize) -> Result<String> {
    let mut s = Vec::new();
    loop {
        if *i >= data.len() {
            break;
        }
        let b = data[*i];
        *i += 1;
        if b == 0 {
            break;
        }
        s.push(b);
    }
    Ok(String::from_utf8_lossy(&s).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// Arranca un stub HTTP que responde con `body` y devuelve su base URL.
    /// El stub atiende una sola petición y cierra.
    async fn spawn_stub(body: &'static str) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            if let Ok((mut socket, _)) = listener.accept().await {
                let mut buf = vec![0u8; 1024];
                // Consume la cabecera de la petición (no hace falta parsearla).
                let _ = socket.read(&mut buf).await;
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = socket.write_all(response.as_bytes()).await;
                let _ = socket.shutdown().await;
            }
        });
        format!("http://{addr}")
    }

    #[tokio::test]
    async fn license_with_success() {
        let base = spawn_stub(r#"{"response":{"player_count":42,"success":1}}"#).await;
        let client = reqwest::Client::new();
        let info = license_with(&client, &base, DEFAULT_APPID).await.unwrap();
        assert!(info.ok);
        assert_eq!(info.players, Some(42));
    }

    #[tokio::test]
    async fn license_with_success_zero() {
        let base = spawn_stub(r#"{"response":{"player_count":0,"success":0}}"#).await;
        let client = reqwest::Client::new();
        let info = license_with(&client, &base, DEFAULT_APPID).await.unwrap();
        assert!(!info.ok);
        assert_eq!(info.players, None);
    }

    #[tokio::test]
    async fn license_with_http_error() {
        // Stub que responde 500: `error_for_status` debe propagar el fallo.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            if let Ok((mut socket, _)) = listener.accept().await {
                let mut buf = vec![0u8; 1024];
                let _ = socket.read(&mut buf).await;
                let _ = socket
                    .write_all(b"HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                    .await;
                let _ = socket.shutdown().await;
            }
        });
        let base = format!("http://{addr}");
        let client = reqwest::Client::new();
        let err = license_with(&client, &base, DEFAULT_APPID).await.unwrap_err();
        assert!(err.to_string().contains(&format!("appid {DEFAULT_APPID}")));
    }

    #[test]
    fn parse_a2s_info_valid() {
        // Cabecera + 'I' + protocolo + 4 strings + appid/players/max/bots/type/env/vis/vac + 3 reserved.
        let mut packet: Vec<u8> = vec![0xFF, 0xFF, 0xFF, 0xFF, b'I', 17];
        packet.extend_from_slice(b"Test Server\0");
        packet.extend_from_slice(b"de_dust2\0");
        packet.extend_from_slice(b"cstrike\0");
        packet.extend_from_slice(b"Counter-Strike\0");
        packet.extend_from_slice(&[60, 10, 32, 0, b'd', b'l', 0, 0, 0, 0, 0, 0]);

        let addr = "127.0.0.1:27015".parse().unwrap();
        let info = parse_a2s_info(&packet, addr).unwrap();
        assert_eq!(info.name, "Test Server");
        assert_eq!(info.map, "de_dust2");
        assert_eq!(info.folder, "cstrike");
        assert_eq!(info.game, "Counter-Strike");
        assert_eq!(info.app_id, 60);
        assert_eq!(info.players, 10);
        assert_eq!(info.max_players, 32);
        assert_eq!(info.bots, 0);
        assert_eq!(info.server_type, 'd');
        assert_eq!(info.environment, 'l');
    }

    #[test]
    fn parse_a2s_info_rejects_garbage() {
        let addr = "127.0.0.1:27015".parse().unwrap();
        assert!(parse_a2s_info(b"nope", addr).is_err());
        assert!(parse_a2s_info(&[0xFF; 10], addr).is_err());
    }
}
