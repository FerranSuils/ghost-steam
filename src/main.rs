use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

use anyhow::{anyhow, Result};
use clap::{Parser, Subcommand};

use ghost_steam::{
    a2s_info, detect_appid_in, find_game, install_game, install_redirect, player_count,
    prepare_emulation, product_info, run_proxy, AppId, Config, InstallOptions, DEFAULT_BIND,
    DEFAULT_SSH_HOST, DEFAULT_UPSTREAM,
};

#[derive(Parser)]
#[command(
    name = "ghost-steam",
    version,
    about = "Emulación de Steam + detección/consulta de servidores para juegos"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Prepara los artefactos de emulación (steam_appid.txt, steam_emu.ini)
    Emu {
        /// AppID del juego
        appid: u32,
        /// Nombre del juego
        #[arg(long, default_value = "")]
        name: String,
        /// Carpeta del juego donde escribir los artefactos
        #[arg(long)]
        game_dir: Option<PathBuf>,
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
    /// Instala un juego del catálogo en un equipo Windows remoto vía SSH
    Install {
        /// AppID o nombre del juego en el catálogo (p. ej. 752580 o "Imperivm")
        game: String,
        /// Alias SSH o destino usuario@host (por defecto: torre, ferri@192.168.1.17)
        #[arg(long, default_value = DEFAULT_SSH_HOST)]
        host: String,
        /// No pedir confirmación (para automatización/CI)
        #[arg(long)]
        yes: bool,
        /// Carpeta remota en Windows donde subir instalador y artefactos
        #[arg(long)]
        remote_dir: Option<String>,
        /// Carpeta local de caché para descargas y artefactos temporales
        #[arg(long)]
        cache_dir: Option<PathBuf>,
        /// Omite la descarga y verificación del instalador; solo genera/sube artefactos
        #[arg(long)]
        skip_download: bool,
        /// Omite la subida por SSH/SCP (útil para probar en local)
        #[arg(long)]
        skip_upload: bool,
    },
    /// Arranca el proxy de verificación de licencias de Steam
    Proxy {
        /// AppIDs a los que conceder licencia (repetible, p. ej. --grant 752580)
        #[arg(long = "grant")]
        grant: Vec<u32>,
        /// Upstream al que reenviar el resto de peticiones
        #[arg(long, default_value = DEFAULT_UPSTREAM)]
        upstream: String,
        /// Dirección de escucha del proxy
        #[arg(long, default_value = DEFAULT_BIND)]
        bind: String,
        /// Sirve además HTTPS en 443 con certificado autofirmado (requiere admin
        /// para importar la raíz de confianza y escribir el hosts)
        #[arg(long)]
        tls: bool,
    },
    /// Instala la entrada de hosts para que api.steampowered.com apunte al proxy
    Redirect,
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    match cli.command {
        Command::Emu {
            appid,
            name,
            game_dir,
        } => {
            let mut cfg = Config::new(appid);
            cfg.name = name;
            cfg.game_dir = game_dir;
            let report = prepare_emulation(&cfg)?;
            println!("Artefactos de emulación preparados para appid {appid}:");
            match report.config_ini {
                Some(p) => println!("  config:   {}", p.display()),
                None => println!("  config:   (sin carpeta de juego, no escrita)"),
            }
            match report.steam_appid_txt {
                Some(p) => println!("  appid:    {}", p.display()),
                None => println!("  appid:    (sin carpeta de juego, no escrito)"),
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
            let addr: SocketAddr = address.parse().map_err(|_| {
                anyhow!("dirección inválida: {address} (formato esperado ip:puerto)")
            })?;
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
        Command::Install {
            game,
            host,
            yes,
            remote_dir,
            cache_dir,
            skip_download,
            skip_upload,
        } => {
            let entry = find_game(&game)?
                .ok_or_else(|| anyhow!("no se encontró '{game}' en el catálogo embebido"))?;
            if !yes {
                println!(
                    "Se instalará '{}' (appid {}) en {}:{}. Pulsa Ctrl-C si no es lo que querías...",
                    entry.name, entry.appid, host, "remoto"
                );
            }
            let mut opts = InstallOptions::for_game(&entry);
            opts.ssh_host = host;
            if let Some(dir) = remote_dir {
                opts.remote_dir = dir;
            }
            if let Some(dir) = cache_dir {
                opts.cache_dir = dir;
            }
            opts.skip_download = skip_download;
            opts.skip_upload = skip_upload;

            let report = install_game(&entry, &opts).await?;
            println!(
                "Instalación preparada para {} (appid {}):",
                report.game.name, report.game.appid
            );
            match report.installer_path {
                Some(p) => println!("  instalador: {}", p.display()),
                None => println!("  instalador: (omitido con --skip-download)"),
            }
            if let Some(p) = report.artifacts.steam_appid_txt {
                println!("  appid:      {}", p.display());
            }
            if let Some(p) = report.artifacts.config_ini {
                println!("  config:     {}", p.display());
            }
            if opts.skip_upload {
                println!("  subida SSH: (omitida con --skip-upload)");
            } else {
                println!(
                    "  subida SSH: {} fichero(s) -> {}:{}",
                    report.uploaded_files.len(),
                    report.ssh_host,
                    report.remote_dir
                );
            }
        }
        Command::Proxy {
            grant,
            upstream,
            bind,
            tls,
        } => {
            run_proxy(grant, upstream, &bind, tls).await?;
        }
        Command::Redirect => {
            install_redirect(DEFAULT_BIND)?;
        }
    }
    Ok(())
}
