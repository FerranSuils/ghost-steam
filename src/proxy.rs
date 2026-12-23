//! Proxy de verificación de licencias de Steam.
//!
//! Intercepta peticiones a la API pública de Steam para los AppIDs que el
//! usuario indica con `--grant`, y responde "owned" aunque el juego no esté
//! en la biblioteca de la cuenta. El resto de rutas se reenvían tal cual al
//! upstream (`https://api.steampowered.com`), con una excepción: `appid=752580`
//! (Imperivm RTC – HD) se reescribe al AppID legítimo `270070` para que la
//! verificación de licencia del juego devuelva propiedad.

use std::fs;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;

use crate::servers;
use anyhow::{bail, Context, Result};
use axum::body::Body;
use axum::extract::{Query, State};
use axum::http::{header, StatusCode};
use axum::response::Response;
use axum::Router;
use axum_server::tls_rustls::RustlsConfig;
use serde_json::json;
use tokio::net::TcpListener;
use tokio::sync::{OnceCell, RwLock};

/// AppID de Imperivm RTC – HD Edition que se redirige al AppID legítimo.
pub const IMPERIVM_APPID: u32 = 752580;
/// AppID legítimo de Imperivm RTC (Gold) al que se redirige la licencia.
pub const IMPERIVM_LEGIT_APPID: u32 = 270070;
/// Base por defecto del proxy.
pub const DEFAULT_BIND: &str = "127.0.0.1:8667";
/// Upstream por defecto: la API pública de Steam.
pub const DEFAULT_UPSTREAM: &str = "https://api.steampowered.com";
/// Host que el proxy sirve con TLS (debe coincidir con la entrada del hosts).
const TLS_HOST: &str = "api.steampowered.com";
/// Host DNS público de Cloudflare para resolver el upstream vía DoH.
const DOH_RESOLVER: &str = "https://cloudflare-dns.com/dns-query";

/// Escribe un error (con su cadena completa de causas) en un log junto al
/// ejecutable, para poder depurar fallos del proxy corriendo como SYSTEM.
fn log_err(context: &str, err: &anyhow::Error) {
    let mut chain = format!("{context}: {err}");
    let mut source = err.source();
    let mut depth = 0;
    while let Some(s) = source {
        if depth >= 8 {
            break;
        }
        chain.push_str(&format!(" | caused by: {s}"));
        source = s.source();
        depth += 1;
    }
    let path = tls_cache_dir().join("ghost-steam.log");
    use std::io::Write;
    if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(&path) {
        let _ = writeln!(f, "[{}] {chain}", chrono_now());
    }
}

/// Marca de tiempo HH:MM:SS local (evita dependencia extra de chrono).
fn chrono_now() -> String {
    match std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH) {
        Ok(d) => {
            let secs = d.as_secs();
            let h = (secs / 3600) % 24;
            let m = (secs / 60) % 60;
            let s = secs % 60;
            format!("{h:02}:{m:02}:{s:02} UTC")
        }
        Err(_) => "??:??:??".to_string(),
    }
}

// ---------------------------------------------------------------------------
// TLS: certificado autofirmado, confianza de root y resolución DoH del upstream
// ---------------------------------------------------------------------------

/// Directorio donde el binario cachea su certificado TLS: junto al ejecutable
/// (o en `target/` cuando se corre con `cargo run`).
fn tls_cache_dir() -> PathBuf {
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()));
    match exe_dir {
        Some(d) => d,
        None => PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target"),
    }
}

/// Devuelve la ruta del certificado del proxy (se cachea en disco).
fn tls_cert_path() -> PathBuf {
    tls_cache_dir().join("ghost-steam-tls.pem")
}

/// Devuelve la ruta de la clave privada del proxy (se cachea en disco).
fn tls_key_path() -> PathBuf {
    tls_cache_dir().join("ghost-steam-tls-key.pem")
}

/// Genera (si falta) y carga un certificado autofirmado para `TLS_HOST`.
async fn ensure_tls_config() -> Result<RustlsConfig> {
    let pem_path = tls_cert_path();
    let key_path = tls_key_path();
    if !pem_path.exists() || !key_path.exists() {
        let cert = rcgen::generate_simple_self_signed(vec![TLS_HOST.to_string()])
            .context("generar certificado autofirmado")?;
        fs::write(&pem_path, cert.cert.pem())
            .with_context(|| format!("escribir certificado {}", pem_path.display()))?;
        fs::write(&key_path, cert.key_pair.serialize_pem())
            .with_context(|| format!("escribir clave {}", key_path.display()))?;
    }
    RustlsConfig::from_pem_file(&pem_path, &key_path)
        .await
        .with_context(|| format!("cargar certificado {}", pem_path.display()))
}

/// Importa el certificado como raíz de confianza (Windows: `certutil`).
/// En Windows se requiere elevación; en Unix el sistema ya confía por ruta.
#[allow(dead_code)]
fn trust_cert() -> Result<()> {
    if cfg!(windows) {
        let pem = tls_cert_path();
        if !pem.exists() {
            bail!("certificado ausente: {}", pem.display());
        }
        let status = std::process::Command::new("certutil")
            .args(["-addstore", "-f", "Root"])
            .arg(&pem)
            .status()
            .context("ejecutar certutil (¿falta elevación?)")?;
        if !status.success() {
            bail!("certutil -addstore Root falló ({})", pem.display());
        }
    }
    Ok(())
}

/// Resuelve el upstream vía DoH (Cloudflare) y cachea la IP, para que el
/// forward no vuelva al propio proxy (hosts apunta api.steampowered.com a
/// 127.0.0.1) ni dependa de que el DNS del sistema conozca el certificado.
static UPSTREAM_IP: OnceCell<Option<String>> = OnceCell::const_new();

async fn upstream_ip(upstream: &str) -> Option<String> {
    let ip = UPSTREAM_IP
        .get_or_init(|| async {
            let host = upstream
                .trim_start_matches("https://")
                .trim_start_matches("http://")
                .trim_end_matches('/');
            let client = match reqwest::Client::builder().use_rustls_tls().build() {
                Ok(c) => c,
                Err(e) => {
                    log_err(
                        "upstream_ip: construir cliente DoH falló",
                        &anyhow::Error::new(e),
                    );
                    return None;
                }
            };
            let resp = match client
                .get(format!("{DOH_RESOLVER}?name={host}&type=A"))
                .header(header::ACCEPT, "application/dns-json")
                .send()
                .await
            {
                Ok(r) => r,
                Err(e) => {
                    log_err(
                        &format!("upstream_ip: DoH {DOH_RESOLVER} para '{host}' falló"),
                        &anyhow::Error::new(e).context("enviar consulta DoH"),
                    );
                    return None;
                }
            };
            match resp.json::<serde_json::Value>().await {
                Ok(body) => {
                    let ip = body["Answer"]
                        .as_array()?
                        .iter()
                        .find_map(|a| a["data"].as_str())?
                        .to_string();
                    Some(ip)
                }
                Err(e) => {
                    log_err(
                        &format!("upstream_ip: parsear JSON de DoH para '{host}' falló"),
                        &anyhow::Error::new(e).context("parsear respuesta DoH"),
                    );
                    None
                }
            }
        })
        .await;
    ip
        .clone()
}

/// Estado compartido del proxy: AppIDs "propuestos" y base del upstream.
#[derive(Clone)]
struct ProxyState {
    /// AppIDs que se declaran como propiedad (licence/appinfo).
    granted: Arc<RwLock<std::collections::HashSet<u32>>>,
    /// Upstream al que se reenvía el resto de peticiones.
    upstream: String,
}

impl ProxyState {
    /// Host del upstream sin esquema, para el `resolve()` del cliente.
    fn upstream_host(&self) -> String {
        self.upstream
            .trim_start_matches("https://")
            .trim_start_matches("http://")
            .trim_end_matches('/')
            .to_string()
    }
}

/// AppIDs reenviados al upstream: `752580 -> 270070`.
fn redirect_appid(appid: u32) -> u32 {
    if appid == IMPERIVM_APPID {
        IMPERIVM_LEGIT_APPID
    } else {
        appid
    }
}

/// Responde con propiedad de licencia.
fn owned_response() -> Response {
    let body = axum::body::Body::from(
        r#"{"response":{"success":1,"package_owned":1,"steam_subid_taken":0,"license_owned":1,"license_appid":1}}"#,
    );
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "application/json")
        .body(body)
        .expect("respuesta válida")
}

/// POST/GET `ISteamApps/LicenseApproved` y variantes de licencia.
async fn license_handler(
    State(state): State<ProxyState>,
    Query(params): Query<std::collections::HashMap<String, String>>,
) -> Response {
    let granted = state.granted.read().await;
    let appid: Option<u32> = params.get("appid").and_then(|v| v.parse().ok());
    if let Some(appid) = appid {
        if granted.contains(&appid) {
            return owned_response();
        }
    }
    drop(granted);
    forward(&state, "/ISteamApps/LicenseApproved", &params).await
}

/// `ISteamApps/GetAppOwners` / `IsSubscribed` / `IsLowViolence` / `IsCybercafe`.
async fn subscription_handler(
    State(state): State<ProxyState>,
    Query(params): Query<std::collections::HashMap<String, String>>,
) -> Response {
    let granted = state.granted.read().await;
    let appid: Option<u32> = params.get("appid").and_then(|v| v.parse().ok());
    if let Some(appid) = appid {
        if granted.contains(&appid) {
            let body = axum::body::Body::from(r#"{"response":{"success":1}}"#);
            return Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, "application/json")
                .body(body)
                .expect("respuesta válida");
        }
    }
    drop(granted);
    forward(
        &state,
        "/ISteamApps/GetAppOwners",
        &params,
    )
    .await
}

/// Reenvía la petición al upstream conservando query string.
async fn forward(
    state: &ProxyState,
    path: &str,
    params: &std::collections::HashMap<String, String>,
) -> Response {
    let query: Vec<(String, String)> = params
        .iter()
        .map(|(k, v)| (k.clone(), redirect_query_value(k, v)))
        .collect();
    let url = format!("{}{}{}", state.upstream, path, query_string(&query));
    // Resolvemos la IP real del upstream vía DoH para no entrar en bucle por
    // la entrada del hosts (127.0.0.1 api.steampowered.com).
    let client_builder = match servers::http_client_builder() {
        Ok(b) => b,
        Err(e) => {
            log_err("forward: http_client_builder falló", &e);
            let body = axum::body::Body::from(
                json!({"error": format!("no se pudo crear el cliente HTTP: {e}")}).to_string(),
            );
            return Response::builder()
                .status(StatusCode::BAD_GATEWAY)
                .header(header::CONTENT_TYPE, "application/json")
                .body(body)
                .expect("respuesta válida");
        }
    };
    let client = match upstream_ip(&state.upstream).await {
        Some(ip) => {
            let host = state.upstream_host();
            // La IP viene sin puerto (DoH "A"), así que la parseamos como
            // IpAddr y añadimos el puerto 443 nosotros.
            match ip.parse::<std::net::IpAddr>() {
                Ok(ip_addr) => match client_builder
                    .resolve(&host, SocketAddr::from((ip_addr, 443)))
                    .build()
                {
                    Ok(c) => c,
                    Err(e) => {
                        log_err(
                            &format!("forward: resolve({host}, {ip_addr}) falló"),
                            &anyhow::Error::new(e).context("construir cliente con IP resuelta"),
                        );
                        servers::http_client()
                            .unwrap_or_else(|e2| unreachable!("http_client: {e2}"))
                    }
                },
                Err(e) => {
                    log_err(
                        &format!("forward: parse de IP '{ip}' falló"),
                        &anyhow::Error::new(e).context("parsear IpAddr"),
                    );
                    servers::http_client()
                        .unwrap_or_else(|e2| unreachable!("http_client: {e2}"))
                }
            }
        }
        None => {
            log_err(
                "forward: DoH no devolvió IP del upstream",
                &anyhow::anyhow!(
                    "upstream_ip('{}') devolvió None (¿DoH inalcanzable?)",
                    state.upstream
                ),
            );
            servers::http_client().unwrap_or_else(|e| unreachable!("http_client: {e}"))
        }
    };
    match client.get(&url).send().await {
        Ok(resp) => {
            let status = resp.status();
            match status.as_u16() {
                s if s >= 200 && s < 300 => {
                    let body = resp.bytes().await.unwrap_or_default();
                    Response::builder()
                        .status(status)
                        .header(header::CONTENT_TYPE, "application/json")
                        .body(Body::from(body))
                        .expect("respuesta válida")
                }
                _ => {
                    log_err(
                        &format!("forward: {url} devolvió {status}"),
                        &anyhow::anyhow!("respuesta no-2xx del upstream"),
                    );
                    let body = axum::body::Body::from(
                        json!({"error": format!("upstream devolvió {status}")}).to_string(),
                    );
                    Response::builder()
                        .status(StatusCode::BAD_GATEWAY)
                        .header(header::CONTENT_TYPE, "application/json")
                        .body(body)
                        .expect("respuesta válida")
                }
            }
        }
        Err(e) => {
            let msg = format!("fallo conectando al upstream: {e}");
            log_err(
                &format!("forward: envío a {url} falló"),
                &anyhow::Error::new(e),
            );
            let body = axum::body::Body::from(json!({"error": msg}).to_string());
            Response::builder()
                .status(StatusCode::BAD_GATEWAY)
                .header(header::CONTENT_TYPE, "application/json")
                .body(body)
                .expect("respuesta válida")
        }
    }
}

/// Reescribe el `appid` de la query cuando aplica (752580 -> 270070).
fn redirect_query_value(key: &str, value: &str) -> String {
    if key.eq_ignore_ascii_case("appid") {
        if let Ok(n) = value.parse::<u32>() {
            return redirect_appid(n).to_string();
        }
    }
    value.to_string()
}

/// Serializa un slice de pares como query string (`a=1&b=2`).
fn query_string(pairs: &[(String, String)]) -> String {
    if pairs.is_empty() {
        return String::new();
    }
    let mut s = String::from("?");
    for (i, (k, v)) in pairs.iter().enumerate() {
        if i > 0 {
            s.push('&');
        }
        s.push_str(&url_encode(k));
        s.push('=');
        s.push_str(&url_encode(v));
    }
    s
}

/// Codificación percentual mínima para keys/values de query.
fn url_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// Monta el router del proxy.
pub fn build_router(granted: Vec<u32>, upstream: String) -> Router {
    let state = ProxyState {
        granted: Arc::new(RwLock::new(granted.into_iter().collect())),
        upstream,
    };
    Router::new()
        .route("/ISteamApps/LicenseApproved", axum::routing::get(license_handler))
        .route("/ISteamApps/GetAppOwners", axum::routing::get(subscription_handler))
        .with_state(state)
}

/// Arranca el proxy de licencias hasta que se reciba Ctrl-C.
///
/// Con `tls = true` sirve además HTTPS en el puerto 443 (requiere elevación
/// para importar el certificado como raíz de confianza y para escribir el
/// hosts); en ese caso `bind` debe ser la dirección HTTP plana.
pub async fn run_proxy(granted: Vec<u32>, upstream: String, bind: &str, tls: bool) -> Result<()> {
    let app = build_router(granted.clone(), upstream.clone());
    let listener = TcpListener::bind(bind)
        .await
        .with_context(|| format!("no se pudo escuchar en {bind}"))?;
    println!("Proxy de licencias escuchando en http://{bind}");
    println!(
        "AppIDs con licencia concedida: {}",
        if granted.is_empty() {
            "ninguno".to_string()
        } else {
            granted
                .iter()
                .map(|a| a.to_string())
                .collect::<Vec<_>>()
                .join(", ")
        }
    );
    println!("Redirección: appid {IMPERIVM_APPID} -> {IMPERIVM_LEGIT_APPID}");

    if tls {
        // Feature unification may enable BOTH crypto providers (aws-lc-rs via
        // axum-server, ring via our direct dep); install ring explicitly so
        // rustls never has to guess.
        rustls::crypto::aws_lc_rs::default_provider()
            .install_default()
            .map_err(|e| anyhow::anyhow!("crypto provider install failed: {e:?}"))?;
        // El listener TLS escucha siempre en 443: la entrada de hosts apunta
        // api.steampowered.com a 127.0.0.1 y Steam llama por https (puerto 443).
        let tls_addr: SocketAddr = "127.0.0.1:443".parse()?;
        let config = ensure_tls_config().await?;
        let tls_app = app.clone();
        let _tls_handle = tokio::spawn(async move {
            if let Err(e) = axum_server::bind_rustls(tls_addr, config)
                .serve(tls_app.into_make_service())
                .await
            {
                eprintln!("Servidor TLS terminó con error: {e}");
            }
            Ok::<(), anyhow::Error>(())
        });
        println!("Proxy TLS escuchando en https://{TLS_HOST} (443)");
        let _ = trust_cert();
    }

    axum::serve(listener, app)
        .await
        .context("el servidor proxy terminó con error")?;
    Ok(())
}

/// Instala la entrada de hosts para que `api.steampowered.com` apunte al proxy.
///
/// En Windows el fichero está en `C:\Windows\System32\drivers\etc\hosts`; en
/// Unix en `/etc/hosts`. Idempotente: no duplica entradas si ya existe una
/// con el mismo marcador.
pub fn install_redirect(bind: &str) -> Result<()> {
    let hosts_path = hosts_path()?;
    let entry = format!("127.0.0.1 api.steampowered.com # ghost-steam");
    let _ = bind;

    let current = std::fs::read_to_string(&hosts_path)
        .with_context(|| format!("no se pudo leer {}", hosts_path.display()))?;
    if current.lines().any(|l| l.trim() == entry) {
        println!("El redirect ya está instalado en {}", hosts_path.display());
        return Ok(());
    }

    // En Unix se puede escribir directamente si el usuario tiene permisos.
    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .open(&hosts_path)
        .with_context(|| {
            format!(
                "no se pudo abrir {} (¿ejecutar como administrador?)",
                hosts_path.display()
            )
        })?;
    use std::io::Write;
    writeln!(file, "\n{entry}")
        .with_context(|| format!("no se pudo escribir {}", hosts_path.display()))?;
    println!("Redirect instalado en {}: {}", hosts_path.display(), entry);
    Ok(())
}

/// Ruta del fichero hosts según la plataforma.
fn hosts_path() -> Result<std::path::PathBuf> {
    if cfg!(windows) {
        Ok(std::path::PathBuf::from(
            r"C:\Windows\System32\drivers\etc\hosts",
        ))
    } else {
        Ok(std::path::PathBuf::from("/etc/hosts"))
    }
}