# ghost-steam

Utilidades en Rust para juegos "piratas" (sin Steam): **emulación de Steam** en el
directorio del juego y **detección/consulta de servidores**.

## Requisitos

- Rust (toolchain `stable`, fijada en `rust-toolchain.toml`; instalada con rustup).

## Uso

```bash
# Emulación: crea steam_appid.txt, steam_emu.ini y un stub steam_api64.so
cargo run -- emu <APPID> --name "<nombre>" [--game-dir <dir>] [--with-stub]

# Detección: busca steam_appid.txt en un directorio e imprime el appid
cargo run -- detect <dir>

# Jugadores online actuales (API pública GetNumberOfCurrentPlayers)
cargo run -- players <APPID>

# Información del producto (API pública appdetails)
cargo run -- info <APPID>

# Consulta A2S_INFO a un servidor (protocolo UDP de Valve)
cargo run -- probe <ip:puerto> [--timeout-secs 3]

# Instalación remota en Windows vía SSH (alias por defecto: torre, ferri@192.168.1.17)
cargo run -- install <appid|nombre> [--host torre] [--remote-dir C:/Users/ferri/Games/752580] [--skip-download] [--skip-upload] [--with-stub]
```

Ejemplo:

```bash
cargo run -- emu 730 --name "Counter-Strike 2" --game-dir /ruta/al/juego --with-stub
cargo run -- players 730
cargo run -- probe 1.2.3.4:27015
cargo run -- install 752580 --skip-download --skip-upload
```

## Estructura

- `catalog/` — fichas TOML de juegos embebidas en el binario (`include_str!`).
- `src/catalog.rs` — parser y búsqueda del catálogo embebido (`parse_entry`, `embedded_catalog`, `find_game`).
- `src/install.rs` — descarga condicional, verificación SHA256, generación de artefactos y subida vía SSH/SCP.
- `src/emu.rs` — preparación de artefactos de emulación (`prepare_emulation`, `write_steam_api_stub`, `summarize`).
- `src/appid.rs` — lectura/escritura/detección de `steam_appid.txt`.
- `src/servers.rs` — consultas a las APIs de Steam y parser A2S_INFO.
- `src/main.rs` — CLI con clap.