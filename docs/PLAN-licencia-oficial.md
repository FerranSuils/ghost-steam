# Plan — Licencia vía proxy + conexión a servidores oficiales Steam

**AppID:** 752580 (Great Battles of Rome HD) · **Torre:** 192.168.1.17 · **Proxy:** ghost-steam (SYSTEM, 127.0.0.1:443/8667)

## Realidad técnica (por qué el proxy hoy NO ve la licencia)

- El `steam_api.dll` **genuino** de Valve autentica por **IPC local** (named pipe / shared memory) con el `steam.exe` cliente, **no por HTTPS**.
- El punto de intercepción actual del proxy (`hosts` → `127.0.0.1 api.steampowered.com` + TLS en :443) cubre peticiones **HTTPS del cliente/host**, pero el juego nunca genera esa petición para 752580 → log vacío.
- Error observado: `ConnectToGlobalUser failed` — hipótesis: **desajuste de versión DLL** (10.87.46.89) vs cliente (11.36.18.21).

## Ruta A (recomendada): alinear DLL + dejar que el cliente autorice

1. **Backup** del `steam_api.dll` original (SHA256 `1CB8B7CB…`, 280728 B).
2. **Sustituir** por `steam_api.dll` del **Steamworks SDK ≥ 1.65** (compat client 11.x). Solo con el juego **cerrado** (ventana abierta ahora).
3. Reiniciar **solo el juego** (no Steam). Verificar en `imperivm-mod.log` que desaparece `ConnectToGlobalUser failed`.
4. El cliente Steam (cuenta stevenfloyd650) pasa la licencia por IPC; el proxy sigue cubriendo el **forward 752580→270070** (tienda/CDN) y el grant TLS.

## Ruta B (multiplayer sin licencia): VPNSharp + modo Vpn/Lan

- `vpn.exe` (helper VPNSharp) + opción **"Vpn/Lan"** del juego; escucha en **puerto 40450**.
- Instrucciones ya desplegadas en `C:\Users\ferri\Desktop\MULTIJUGADOR-VpnLan.txt`.
- Pure "Online" requeriría abrir puertos en el router (Hetzner/Fritz) — aplazado.

## Ficheros necesarios

| # | Fichero | Estado | Acción |
|---|---------|--------|--------|
| 1 | `steam_api.dll` original (backup) | existe en juego | copiar a `backup\steam_api.dll.orig` |
| 2 | `steam_api.dll` SDK ≥1.65 | **falta** | descargar del Steamworks SDK (redist `win`) |
| 3 | `steam_appid.txt` | existe (6 B `752580`) | verificar sin BOM |
| 4 | `ghost-steam.exe` (Windows) | desplegado (SHA256 `a91465b1…`) | ninguno |
| 5 | Task `GhostSteamProxy` | creada + RestartOnFailure | ninguno |
| 6 | `catalog/752580.toml` | existe | ninguno |
| 7 | `MULTIJUGADOR-VpnLan.txt` | en escritorio torre | entregar al usuario |

## Orden de ejecución (cuando el usuario no juegue)

1. `find_dll.ps1` → inventario de DLLs (versiones/SHA256) en torre.
2. Backup DLL original.
3. Swap a DLL 1.65+.
4. Lanzar juego, leer log, confirmar licencia.
5. Si OK → dejar task `\GBR` + proxy como estado final.