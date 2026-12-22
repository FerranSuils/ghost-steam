use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

use anyhow::{anyhow, Result};
use clap::{Parser, Subcommand};

use pirate_steam::{
    a2s_info, detect_appid_in, prepare_emulation, product_info, player_count, AppId, Config,
};

#[derive(Parser)]
#[command(
    name = "pirate-steam",
    version,
    about = "Emulación de Steam + detección/consulta de servidores para juegos"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Prepara los artefactos de emulación (steam_appid.txt, steam_emu.ini, stub)
    Emu {
        /// AppID del juego
        appid: u32,
        /// Nombre del juego
        #[arg(long, default_value = "")]
        name: String,
        /// Carpeta del juego donde escribir los artefactos
        #[arg(long)]
        game_dir: Option<PathBuf>,
        /// Escribe también un stub steam_api vacío
        #[arg(long)]
        with_stub: bool,
    },
    /// Jugadores online actuales de un juego (API pública de Steam)
    Players { appid: u32 },
    /// Información de un producto de la Store
    Info { appid: u32 },
    /// Consulta A2S_INFO a un servidor (dirección ip:puerto)
    Probe {
        /// ip:puerto del servidor, p. ej. 207.126.112.10:27015
        address: String,
        /// Timeout en segundos
        #[arg(long, default_value_t = 5)]
        timeout_secs: u64,
    },
    /// Detecta el AppID de un juego en un directorio
    Detect {
        /// Carpeta del juego
        dir: PathBuf,
    },
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    match cli.command {
        Command::Emu {
            appid,
            name,
            game_dir,
            with_stub,
        } => {
            let mut cfg = Config::new(appid);
            cfg.name = name;
            cfg.game_dir = game_dir;
            let report = prepare_emulation(&cfg, with_stub)?;
            println!("Artefactos de emulación preparados para appid {appid}:");
            match report.config_ini {
                Some(p) => println!("  config:   {}", p.display()),
                None => println!("  config:   (sin carpeta de juego, no escrita)"),
            }
            match report.steam_appid_txt {
                Some(p) => println!("  appid:    {}", p.display()),
                None => println!("  appid:    (sin carpeta de juego, no escrito)"),
            }
            match report.steam_api_stub {
                Some(p) => println!("  stub:     {}", p.display()),
                None => println!("  stub:     (no solicitado)"),
            }
        }
        Command::Players { appid } => {
            let count = player_count(appid).await?;
            println!("appid {appid}: {count} jugadores online");
        }
        Command::Info { appid } => {
            let value = product_info(appid).await?;
            let data = value
                .get(appid.to_string())
                .and_then(|v| v.get("data"))
                .ok_or_else(|| anyhow!("la Store no devolvió datos para appid {appid}"))?;

            let name = data
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("(sin nombre)");
            let genres = data
                .get("genres")
                .and_then(|v| v.as_array())
                .map(|a| {
                    a.iter()
                        .filter_map(|g| g.get("description").and_then(|d| d.as_str()))
                        .collect::<Vec<_>>()
                        .join(", ")
                })
                .unwrap_or_else(|| "(sin géneros)".to_string());
            let price = data
                .get("price_overview")
                .and_then(|p| p.get("final_formatted"))
                .and_then(|v| v.as_str())
                .unwrap_or("gratis / sin precio");

            println!("{} (appid {appid})", name);
            println!("  géneros: {}", genres);
            println!("  precio:   {}", price);
        }
        Command::Probe {
            address,
            timeout_secs,
        } => {
            let addr: SocketAddr = address
                .parse()
                .map_err(|_| anyhow!("dirección inválida: {address} (formato esperado ip:puerto)"))?;
            match a2s_info(addr, Duration::from_secs(timeout_secs)).await {
                Ok(s) => println!(
                    "{} | {} | {} | jugadores {}/{} (bots {}) | mapa {} | appid {} | vac {}",
                    addr,
                    s.name,
                    s.game,
                    s.players,
                    s.max_players,
                    s.bots,
                    s.map,
                    s.app_id,
                    if s.vac == 1 { "sí" } else { "no" },
                ),
                Err(e) => println!("sin respuesta A2S en {address}: {e}"),
            }
        }
        Command::Detect { dir } => match detect_appid_in(&dir)? {
            Some(AppId(id)) => println!("appid detectado en {}: {id}", dir.display()),
            None => println!(
                "no se encontró steam_appid.txt ni appid_*.dll en {}",
                dir.display()
            ),
        },
    }
    Ok(())
}