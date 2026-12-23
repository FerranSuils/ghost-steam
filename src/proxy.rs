//! Proxy de verificación de licencias de Steam.
//!
//! Intercepta peticiones a la API pública de Steam para los AppIDs que el
//! usuario indica con `--grant`, y responde "owned" aunque el juego no esté
//! en la biblioteca de la cuenta. El resto de rutas se reenvían tal cual al
//! upstream (`https://api.steampowered.com`), con una excepción: `appid=752580`
//! (Imperivm RTC – HD) se reescribe al AppID legítimo `270070` para que la
//! verificación de licencia del juego devuelva propiedad.

use std::sync::Arc;

use anyhow::{Context, Result};
use axum::body::Body;
use axum::extract::{Query, State};
use axum::http::{header, StatusCode};
use axum::response::Response;
use axum::Router;
use serde_json::json;
use tokio::sync::RwLock;

use crate::servers::http_client;

/// AppID de Imperivm RTC – HD Edition que se redirige al AppID legítimo.
pub const IMPERIVM_APPID: u32 = 752580;
/// AppID legítimo de Imperivm RTC (Gold) al que se redirige la licencia.
pub const IMPERIVM_LEGIT_APPID: u32 = 270070;
/// Base por defecto del proxy.
pub const DEFAULT_BIND: &str = "127.0.0.1:8667";
/// Upstream por defecto: la API pública de Steam.
pub const DEFAULT_UPSTREAM: &str = "https://api.steampowered.com";

/// Estado compartido del proxy: AppIDs "propuestos" y base del upstream.
#[derive(Clone)]
struct ProxyState {
    /// AppIDs que se declaran como propiedad (licence/appinfo).
    granted: Arc<RwLock<std::collections::HashSet<u32>>>,
    /// Upstream al que se reenvía el resto de peticiones.
    upstream: String,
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
    let client = match http_client() {
        Ok(c) => c,
        Err(e) => {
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
            let body = axum::body::Body::from(
                json!({"error": format!("fallo conectando al upstream: {e}")}).to_string(),
            );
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
pub async fn run_proxy(granted: Vec<u32>, upstream: String, bind: &str) -> Result<()> {
    let app = build_router(granted.clone(), upstream.clone());
    let listener = tokio::net::TcpListener::bind(bind)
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