# Plan de Diseño — Ghost Steam: Fase 2 (Multiplayer / Networking)

> **Estado:** Diseño + prototipo mínimo (`proto.rs`)  
> **Alcance:** No modifica `/home/ferran/ghost-steam`. Este documento define la arquitectura, decisiones técnicas, riesgos y roadmap para habilitar multijugador local (LAN) y vía relay sin depender de los servidores de Steam de Valve.

---

## (a) APIs de Steam usadas por *Imperivm RTC - HD Edition* para multiplayer

**Datos confirmados públicamente (AppID `752580`):**
- *Imperivm RTC - HD Edition "Great Battles of Rome"* (remaster sobre motor Haemimont / FX Interactive) soporta partidas de **hasta 8 jugadores** (1v1, 2v2, 3v3, 4v4).
- La instalación incluye referencias a un componente **`vpn`** auxiliar y los foros oficiales de soporte indican que el tráfico de partida requiere abrir los puertos **UDP `40444–40447`**, lo que confirma que el plano de datos real (sincronización de partida) viaja mayoritariamente por **UDP directo/P2P**, no solo por relay de Valve.
- Los reportes de usuarios en Steam/ProtonDB destacan fallos históricos en el *online multiplayer* y la existencia de partidas LAN clásicas.

**Interfaces Steamworks típicas (`steam_api.dll` / `steam_api64.dll`) relevantes para este tipo de juegos (y a verificar en el binario real antes de implementar):**

| Interfaz Steamworks | Rol en multiplayer | Prioridad Fase 2 |
| --- | --- | --- |
| `ISteamUser` | `GetSteamID()`, `GetAuthSessionTicket()`, `BeginAuthSession()`, `EndAuthSession()` (identidad y auth local) | **Alta** |
| `ISteamMatchmaking` | Creación/búsqueda de lobbies (`CreateLobby`, `RequestLobbyList`, `JoinLobby`, metadatos `SetLobbyData`) | **Alta** |
| `ISteamMatchmakingServers` | Consulta al master server y ping a servidores (`RequestInternetServerList`, `PingServer`) | **Alta** |
| `ISteamGameServer` | Registro de servidor dedicado/host, heartbeats y validación de tickets | **Media** |
| `ISteamNetworking` (legacy) | Paquetes P2P por `CSteamID` (`SendP2PPacket`, `ReadP2PPacket`, `AcceptP2PSessionWithUser`) | **Alta** |
| `ISteamNetworkingSockets` / `ISteamNetworkingMessages` | Sockets modernos orientados a conexión / tipo UDP sobre identidad Steam | **Media** (según SDK) |
| `ISteamFriends` | Presencia, invitaciones y `JoinGame` hacia el lobby del anfitrión | **Media** |
| `ISteamUtils` / `SteamAPI_RunCallbacks` | AppID (`752580`), bucle de callbacks asíncronos | **Alta** |

> **Verificación pendiente (Hito 0):** Inspeccionar en la torre Windows qué DLL exacta carga el juego (`steam_api.dll` 32-bit vs `steam_api64.dll` 64-bit) y capturar las llamadas reales (con `dumpbin /imports` o un proxy logger mínimo) para no implementar APIs que el juego ni invoca. También verificar si el `vpn` / servidor dedicado propio del juego se conecta a una URL fija de FX/Haemimont fuera de Steam.

---

## (b) Evaluación de estrategias

| Estrategia | Cómo funciona | Ventajas | Desventajas | Veredicto |
| --- | --- | --- | --- | --- |
| **1. Proxy de SteamCMD** | Redirigir tráfico hacia una instancia local/remota de SteamCMD | Útil para descargas/gestión de archivos | SteamCMD no es un servidor de matchmaking, auth ni P2P para juegos; sigue necesitando Valve | **Descartada** |
| **2. Emulación `steam_api` con stub de networking (tipo Goldberg / SmartSteamEmu / CreamAPI)** | Sustituir `steam_api(64).dll` por un shim en Rust que emula callbacks, auth sintética, lobbies y P2P | Control total sin Internet; cero dependencia de Valve; compatible con Fase 1 (`steam_appid.txt`, `steam_emu.ini`) | Requiere coincidir ABI y versión de interfaces (`SteamClient0xx`, etc.) con la DLL real del juego | **Adoptada (núcleo)** |
| **3. Relay propio + Fake Master Server (tipo `SteamNetworking` fake server)** | Demonio ligero TCP/UDP que mantiene lista de servidores, coordina sesiones y opcionalmente reenvía UDP | Permite jugar no solo en LAN sino entre subredes/VPN o torres remotas detrás de NAT | Mayor complejidad si se habilita relay de tráfico de juego (latencia, estado) | **Adoptada (opcional para WAN/NAT)** |
| **4. Zeroconf / LAN discovery (broadcast UDP / mDNS)** | Descubrimiento automático de hosts/lobbies en la subred local sin servidor central | Cero configuración en LAN; idéntico al enfoque de Goldberg Emulator | No cruza routers/NAT por sí solo | **Adoptada (modo LAN por defecto)** |

### Decisión recomendada (arquitectura híbrida por capas)
1. **Capa base (obligatoria):** Shim `steam_api(64).dll` en Rust con auth local sintética + cola de callbacks + mapeo `SteamID -> (IP, puerto)`.
2. **Descubrimiento LAN (por defecto):** Anuncio y escucha por **UDP broadcast/multicast** en la red local (sin necesidad de configurar IPs).
3. **Master Server / Relay (opcional para fuera de LAN):** Proceso ligero `ghost-steam-master` (prototipado en `proto.rs`) accesible por TCP para listar/registrar servidores y, en una fase posterior, reenviar paquetes UDP (`40444–40447` o puertos virtuales de `ISteamNetworking`).

---

## (c) Arquitectura propuesta

```text
+-----------------------------------+       +-----------------------------------+
|  Torre Windows A (Host)           |       |  Torre Windows B (Cliente)        |
|                                   |       |                                   |
|  +-----------------------------+  |       |  +-----------------------------+  |
|  | Imperivm RTC HD (752580)    |  |       |  | Imperivm RTC HD (752580)    |  |
|  +--------------+--------------+  |       |  +--------------+--------------+  |
|                 | ABI Steamworks  |       |                 | ABI Steamworks  |
|  +--------------v--------------+  |       |  +--------------v--------------+  |
|  | ghost-steam shim            |  |       |  | ghost-steam shim            |  |
|  | (steam_api.dll / _64.dll)   |  |       |  | (steam_api.dll / _64.dll)   |  |
|  |  - Fake Auth / SteamID      |  |       |  - Fake Auth / SteamID      |  |
|  |  - Matchmaking / Lobbies    |  |       |  - Matchmaking / Lobbies    |  |
|  |  - P2P / Sockets router     |  |       |  - P2P / Sockets router     |  |
|  |  - steam_emu.ini / appid    |  |       |  - steam_emu.ini / appid    |  |
|  +----+------------------+-----+  |       |  +----+------------------+-----+  |
+-------|------------------|--------+       +-------|------------------|--------+
        |                  |                        |                  |
        | UDP Broadcast    | Tráfico directo UDP    | UDP Broadcast    |
        | (LAN discovery)  | (40444-40447 / P2P)    | (LAN discovery)  |
        |                  +<---------------------->+                  |
        |                                                              |
        +------------------->  +--------------------------+  <---------+
            TCP (PING/LIST/    | ghost-steam-master       |
            REGISTER)          | (proto.rs -> Fase 2b)    |
                               |  - Registro en memoria   |
                               |  - Lista de servidores   |
                               |  - Heartbeats / TTL      |
                               |  - Relay UDP (opcional)  |
                               +--------------------------+
```

**Flujo resumido de partida:**
1. El juego inicia y carga `ghost-steam` shim, leyendo `steam_appid.txt` (`752580`) y `steam_emu.ini` (SteamID local, modo `lan` o `master=host:27011`, nick).
2. El host crea lobby (`ISteamMatchmaking`) o servidor (`ISteamGameServer`). El shim publica la entrada por UDP broadcast en LAN y, si está configurado, la registra vía TCP en `ghost-steam-master`.
3. El cliente consulta lobbies/servidores: recibe respuestas locales (LAN) y/o la lista del `ghost-steam-master`.
4. Al unirse, ambos shims resuelven `SteamID <-> IP:puerto` y cursan paquetes de juego directamente por UDP (o vía relay si están detrás de NAT estricto).

---

## (d) Riesgos y mitigaciones

| Riesgo | Impacto | Mitigación |
| --- | --- | --- |
| **Desajuste de ABI / versión de interfaz Steamworks** (`SteamClient017/020`, vtables 32 vs 64 bits) | Crash inmediato al iniciar el juego | Hito 0 obligatorio: inspeccionar imports/exports reales y registrar llamadas con un proxy *pass-through* antes de reemplazar stubs. |
| **Dependencia oculta de servidor dedicado externo / `vpn` propio** | El juego ignora Steam matchmaking y falla al conectar | Analizar tráfico de red con Wireshark/netstat y configuración de `steam_emu.ini` / ficheros del juego; redirigir vía DNS/hosts si usa endpoints propios. |
| **Firewall de Windows / NAT bloqueando UDP `40444–40447` o broadcast** | Salas visibles pero fallo al entrar o desincronización | Documentar reglas de Windows Firewall, ofrecer fallback al modo relay UDP y permitir puerto configurable en `steam_emu.ini`. |
| **Timeouts y desincronización en RTS (lockstep)** | Partidas caídas si hay jitter o pérdida en el relay | Priorizar UDP directo en LAN; en relay evitar TCP para datos de juego y mantener buffers mínimos. |
| **Colisión de SteamIDs entre dos torres** | Imposible unirse a la misma sala | Derivar SteamID determinista pero único (hash de `hostname + nick` o valor explícito en `steam_emu.ini`). |
| **Alcance excesivo en la implementación** | Retrasos intentando clonar todo Steamworks | Implementar únicamente las interfaces realmente llamadas por los juegos objetivo (empezando por AppID `752580`). |

---

## (e) Roadmap por hitos y estimación

| Hito | Entregables | Estimación |
| --- | --- | --- |
| **Hito 0 — Reconocimiento** | Inventario de DLL (`32/64-bit`), exports/imports reales de *Imperivm RTC HD* (`752580`), captura de red en arranque y verificación del ejecutable `vpn` incluido. | **1–2 días** |
| **Hito 1 — Master server TCP/UDP mínimo** | Evolucionar `proto.rs` a protocolo binario/JSON con TTL, heartbeats, filtros por AppID y CLI de diagnóstico. | **2–3 días** |
| **Hito 2 — Shim `steam_api` v2 (Auth + Callbacks)** | `GetSteamID`, tickets sintéticos, `SteamAPI_RunCallbacks` y lectura de `steam_emu.ini` extendido (`mode`, `master`, `nick`, `steam_id`). | **3–5 días** |
| **Hito 3 — Matchmaking LAN (Discovery + Lobbies)** | `ISteamMatchmaking` + `ISteamMatchmakingServers` respaldados por UDP broadcast y/o consulta a `ghost-steam-master`. | **4–6 días** |
| **Hito 4 — Transporte P2P / Sockets** | `ISteamNetworking` (y `ISteamNetworkingSockets` si el binario lo requiere) mapeando `SteamID` a sockets UDP directos + prueba real entre 2 torres Windows en LAN. | **5–8 días** |
| **Hito 5 — Relay UDP opcional (WAN/NAT)** | Modo relay en `ghost-steam-master` para atravesar NAT estricto o VPNs; pruebas de latencia/estabilidad con 2–4 jugadores. | **4–6 días** |

**Estimación total aproximada:** **3–5 semanas** de trabajo iterativo (1–2 semanas hasta un primer lobby visible entre dos PCs en LAN).
