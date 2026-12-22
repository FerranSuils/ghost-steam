# Notas de auditoría — ghost-steam (pendiente de aplicar)

Auditoría de solo lectura sobre `servers.rs`, `emu.rs`, timeouts y tests.
Nota: la auditoría cita el appid 2554040; el correcto es **752580** (Imperivm RTC HD, verificado vía Store API).

## Alto
1. `servers.rs` `parse_a2s_info`: el campo AppID es `u16` LE (2 bytes), no 1. Ajustar `need!` y parsear EDF por bits (`0x80` GameID, `0x10` Spec, `0x40` Password, `0x20` Visibility, `0x01` GameID 64-bit).
2. `servers.rs`: soportar challenge `0x41`/'A' (reenviar A2S_INFO con 4 bytes de challenge, máx. 1-2 reintentos).
3. `servers.rs`: validar API con `response.result == 1` / `success == true`, no `unwrap_or(1)`.
4. `emu.rs`: stub `steam_api64.dll` vacío, condicionado a `target_os = windows`; permitir flag de plataforma/arquitectura (32 y 64-bit), backup `.bak` antes de sobrescribir, y opción de copiar DLL real desde `cfg.steam_api_path`.
5. Tests: 0% de cobertura; añadir unit tests de `parse_a2s_info` (válido, challenge, truncado, EDF), `read_string`, appid read/write/detect, `Config::to_ini`, `prepare_emulation`.

## Medio
6. HTTP: reutilizar cliente, `connect_timeout`, retry con backoff en 5xx/red, límite de tamaño de body (1-2 MiB) antes de `serde_json::from_slice`.
7. UDP: bind `[::]:0` si IPv6; retry de envío/recepción configurable.
8. Paths: canonicalizar directorio, rechazar `appid == 0`, acotar tamaño de lectura en `read_steam_appid`.
9. `config.rs::to_ini`: sanitizar `\r`/`\n` en `name` y rutas (inyección INI).

## Bajo
10. Alinear doc comments y mensajes CLI (`steam_api.ini`, `appid_*.dll` → `*.steam_appid`).
11. `Probe` debe salir con código != 0 si falla la consulta.
12. `read_string`: error en EOF sin `\0`, no truncado silencioso.
13. Añadir `cargo audit` en CI.

## Estado
- [ ] Pendiente de aplicar tras completarse la tarea del instalador (evitar conflictos en `emu.rs`/`main.rs`).