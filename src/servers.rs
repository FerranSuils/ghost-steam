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

fn http_client() -> Result<reqwest::Client> {
    reqwest::Client::builder()
        .user_agent("ghost-steam/0.1")
        .timeout(Duration::from_secs(15))
        .build()
        .context("no se pudo crear el cliente HTTP")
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
