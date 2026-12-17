use crate::config::{write_private_file, AppConfig, AppPaths};
use anyhow::{anyhow, bail, Context, Result};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use rand::Rng;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::{Mutex, RwLock};
use url::Url;

pub const SPOTIFY_AUTH_URL: &str = "https://accounts.spotify.com/authorize";
pub const SPOTIFY_TOKEN_URL: &str = "https://accounts.spotify.com/api/token";

pub const SPOTIFY_SCOPES: &[&str] = &[
    "user-read-playback-state",
    "user-modify-playback-state",
    "user-read-currently-playing",
    "user-library-read",
    "user-library-modify",
    "playlist-read-private",
    "playlist-read-collaborative",
    "playlist-modify-private",
    "playlist-modify-public",
    "user-read-recently-played",
    "user-top-read",
];

const PKCE_CHARSET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-._~";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoredTokens {
    pub access_token: String,
    pub refresh_token: String,
    pub expires_at_epoch: u64,
    #[serde(default)]
    pub scope: String,
}

impl StoredTokens {
    pub fn is_expired_or_near(&self, margin_secs: u64) -> bool {
        let now = now_epoch_secs();
        now.saturating_add(margin_secs) >= self.expires_at_epoch
    }
}

#[derive(Debug, Deserialize)]
struct TokenEndpointResponse {
    access_token: String,
    #[serde(default)]
    refresh_token: Option<String>,
    expires_in: u64,
    #[serde(default)]
    scope: String,
}

pub fn generate_code_verifier() -> String {
    let mut rng = rand::thread_rng();
    (0..64)
        .map(|_| {
            let idx = rng.gen_range(0..PKCE_CHARSET.len());
            PKCE_CHARSET[idx] as char
        })
        .collect()
}

pub fn compute_code_challenge(verifier: &str) -> String {
    let digest = Sha256::digest(verifier.as_bytes());
    URL_SAFE_NO_PAD.encode(digest)
}

pub fn generate_csrf_state() -> String {
    let mut rng = rand::thread_rng();
    (0..24)
        .map(|_| {
            let idx = rng.gen_range(0..62);
            PKCE_CHARSET[idx] as char
        })
        .collect()
}

pub fn build_authorize_url(
    client_id: &str,
    redirect_uri: &str,
    code_challenge: &str,
    state: &str,
) -> Result<String> {
    if client_id.trim().is_empty() {
        bail!("Spotify client_id is empty. Set client_id in LazyVim opts or SPOTIFY_CLIENT_ID.");
    }
    if redirect_uri.contains("localhost") {
        bail!(
            "Invalid redirect_uri '{}': Spotify 2026 OAuth rules prohibit 'localhost'; use 'http://127.0.0.1:<port>/callback'.",
            redirect_uri
        );
    }

    let mut url = Url::parse(SPOTIFY_AUTH_URL)?;
    url.query_pairs_mut()
        .append_pair("client_id", client_id.trim())
        .append_pair("response_type", "code")
        .append_pair("redirect_uri", redirect_uri)
        .append_pair("code_challenge_method", "S256")
        .append_pair("code_challenge", code_challenge)
        .append_pair("state", state)
        .append_pair("scope", &SPOTIFY_SCOPES.join(" "));

    Ok(url.into())
}

#[derive(Clone)]
pub struct AuthManager {
    paths: AppPaths,
    config: Arc<RwLock<AppConfig>>,
    tokens: Arc<RwLock<Option<StoredTokens>>>,
    refresh_mutex: Arc<Mutex<()>>,
    http: reqwest::Client,
    token_url: String,
}

impl AuthManager {
    pub fn new(paths: AppPaths, config: Arc<RwLock<AppConfig>>, http: reqwest::Client) -> Self {
        let initial_tokens = Self::load_tokens_from_disk(&paths.tokens_file);
        Self {
            paths,
            config,
            tokens: Arc::new(RwLock::new(initial_tokens)),
            refresh_mutex: Arc::new(Mutex::new(())),
            http,
            token_url: SPOTIFY_TOKEN_URL.to_string(),
        }
    }

    fn load_tokens_from_disk(path: &std::path::Path) -> Option<StoredTokens> {
        let raw = fs::read_to_string(path).ok()?;
        serde_json::from_str(&raw).ok()
    }

    async fn persist_tokens(&self, tokens: StoredTokens) -> Result<()> {
        let raw = serde_json::to_vec_pretty(&tokens)?;
        write_private_file(&self.paths.tokens_file, &raw)?;
        *self.tokens.write().await = Some(tokens);
        Ok(())
    }

    pub async fn clear_tokens(&self) -> Result<()> {
        *self.tokens.write().await = None;
        if self.paths.tokens_file.exists() {
            let _ = fs::remove_file(&self.paths.tokens_file);
        }
        Ok(())
    }

    pub async fn is_authenticated(&self) -> bool {
        self.tokens.read().await.is_some()
    }

    pub async fn client_id(&self) -> String {
        self.config.read().await.client_id.clone()
    }

    pub async fn update_config(&self, client_id: Option<String>, callback_port: Option<u16>) -> Result<()> {
        let mut cfg = self.config.write().await;
        let mut changed = false;
        if let Some(id) = client_id {
            let trimmed = id.trim();
            if !trimmed.is_empty() && cfg.client_id != trimmed {
                cfg.client_id = trimmed.to_string();
                changed = true;
            }
        }
        if let Some(port) = callback_port {
            if port > 0 && cfg.callback_port != port {
                cfg.callback_port = port;
                changed = true;
            }
        }
        if changed {
            cfg.save(&self.paths)?;
        }
        Ok(())
    }

    /// Returns a valid non-expired access token, refreshing silently if within 60s of expiration.
    pub async fn valid_access_token(&self) -> Result<String> {
        {
            let guard = self.tokens.read().await;
            if let Some(tok) = guard.as_ref() {
                if !tok.is_expired_or_near(60) {
                    return Ok(tok.access_token.clone());
                }
            } else {
                bail!("Not authenticated with Spotify. Run :SpotifyAuth (<leader>ma) first.");
            }
        }

        self.force_refresh().await
    }

    /// Forces an OAuth refresh_token grant serialized behind a mutex.
    pub async fn force_refresh(&self) -> Result<String> {
        let _lock = self.refresh_mutex.lock().await;

        let current = {
            let guard = self.tokens.read().await;
            guard
                .clone()
                .ok_or_else(|| anyhow!("No stored Spotify tokens available to refresh"))?
        };

        // Another task might have just refreshed while we waited for refresh_mutex
        if !current.is_expired_or_near(45) {
            return Ok(current.access_token);
        }

        let client_id = self.config.read().await.client_id.trim().to_string();
        if client_id.is_empty() {
            bail!("Missing Spotify client_id during token refresh");
        }

        log::info!("Refreshing Spotify OAuth access token via PKCE refresh_token...");
        let params = [
            ("grant_type", "refresh_token"),
            ("refresh_token", current.refresh_token.as_str()),
            ("client_id", client_id.as_str()),
        ];

        let resp = self
            .http
            .post(&self.token_url)
            .form(&params)
            .send()
            .await
            .context("Network error while refreshing Spotify token")?;

        if !resp.status().is_success() {
            let status = resp.status();
            let body = resp.text().await.unwrap_or_default();
            bail!("Spotify token refresh failed ({}): {}", status, body);
        }

        let parsed: TokenEndpointResponse = resp
            .json()
            .await
            .context("Invalid JSON from Spotify token endpoint")?;

        let updated = StoredTokens {
            access_token: parsed.access_token.clone(),
            refresh_token: parsed.refresh_token.unwrap_or(current.refresh_token),
            expires_at_epoch: now_epoch_secs() + parsed.expires_in,
            scope: if parsed.scope.is_empty() {
                current.scope
            } else {
                parsed.scope
            },
        };

        self.persist_tokens(updated).await?;
        Ok(parsed.access_token)
    }

    /// Starts the local 127.0.0.1 PKCE callback listener, opens the browser (if requested),
    /// and returns `(authorize_url, join_handle)` so callers can immediately display the URL
    /// while awaiting user completion in the background.
    pub async fn start_pkce_flow(
        &self,
        open_browser: bool,
    ) -> Result<(String, tokio::task::JoinHandle<Result<()>>)> {
        let (client_id, port, redirect_uri) = {
            let cfg = self.config.read().await;
            (
                cfg.client_id.trim().to_string(),
                cfg.callback_port,
                cfg.redirect_uri(),
            )
        };

        if client_id.is_empty() {
            bail!("Spotify client_id no configurado. Agrégalo en opts.client_id o SPOTIFY_CLIENT_ID.");
        }

        let verifier = generate_code_verifier();
        let challenge = compute_code_challenge(&verifier);
        let expected_state = generate_csrf_state();
        let auth_url = build_authorize_url(&client_id, &redirect_uri, &challenge, &expected_state)?;

        let bind_addr = format!("127.0.0.1:{port}");
        let listener = TcpListener::bind(&bind_addr).await.with_context(|| {
            format!(
                "Failed to bind local OAuth callback listener on {} (check if another auth session is already open)",
                bind_addr
            )
        })?;

        if open_browser {
            if let Err(err) = open::that(&auth_url) {
                log::warn!("Could not auto-open browser ({err}); user can open URL manually");
            }
        }

        let manager = self.clone();
        let handle = tokio::spawn(async move {
            let code = tokio::time::timeout(
                Duration::from_secs(180),
                wait_for_oauth_callback(listener, &expected_state),
            )
            .await
            .context("OAuth login timed out after 180 seconds")??;

            manager
                .exchange_authorization_code(&client_id, &redirect_uri, &code, &verifier)
                .await
        });

        Ok((auth_url, handle))
    }

    async fn exchange_authorization_code(
        &self,
        client_id: &str,
        redirect_uri: &str,
        code: &str,
        code_verifier: &str,
    ) -> Result<()> {
        let params = [
            ("client_id", client_id),
            ("grant_type", "authorization_code"),
            ("code", code),
            ("redirect_uri", redirect_uri),
            ("code_verifier", code_verifier),
        ];

        let resp = self
            .http
            .post(&self.token_url)
            .form(&params)
            .send()
            .await
            .context("Failed to contact Spotify token exchange endpoint")?;

        if !resp.status().is_success() {
            let status = resp.status();
            let body = resp.text().await.unwrap_or_default();
            bail!("Spotify authorization_code exchange failed ({}): {}", status, body);
        }

        let parsed: TokenEndpointResponse = resp.json().await?;
        let refresh_token = parsed
            .refresh_token
            .ok_or_else(|| anyhow!("Spotify token exchange did not return a refresh_token"))?;

        let stored = StoredTokens {
            access_token: parsed.access_token,
            refresh_token,
            expires_at_epoch: now_epoch_secs() + parsed.expires_in,
            scope: parsed.scope,
        };
        self.persist_tokens(stored).await?;
        log::info!("Spotify OAuth PKCE authentication completed and saved!");
        Ok(())
    }
}

async fn wait_for_oauth_callback(listener: TcpListener, expected_state: &str) -> Result<String> {
    loop {
        let (mut stream, _) = listener.accept().await?;
        let mut buf = vec![0u8; 4096];
        let n = stream.read(&mut buf).await?;
        if n == 0 {
            continue;
        }
        let req_text = String::from_utf8_lossy(&buf[..n]);
        let first_line = req_text.lines().next().unwrap_or("");
        let path_part = first_line.split_whitespace().nth(1).unwrap_or("/");

        // Ignore browser favicon probes
        if path_part.starts_with("/favicon") {
            let _ = stream
                .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                .await;
            continue;
        }

        let parsed_url = Url::parse(&format!("http://127.0.0.1{path_part}"))
            .context("Malformed callback URL received on loopback listener")?;

        let mut code: Option<String> = None;
        let mut state: Option<String> = None;
        let mut oauth_err: Option<String> = None;

        for (k, v) in parsed_url.query_pairs() {
            match k.as_ref() {
                "code" => code = Some(v.into_owned()),
                "state" => state = Some(v.into_owned()),
                "error" => oauth_err = Some(v.into_owned()),
                _ => {}
            }
        }

        if let Some(err) = oauth_err {
            let html = render_callback_html(false, &format!("Autorización cancelada o denegada: {err}"));
            let _ = write_http_html(&mut stream, "400 Bad Request", &html).await;
            bail!("Spotify OAuth error: {}", err);
        }

        if state.as_deref() != Some(expected_state) {
            let html = render_callback_html(false, "Estado CSRF inválido en el callback OAuth.");
            let _ = write_http_html(&mut stream, "400 Bad Request", &html).await;
            bail!("CSRF state mismatch on OAuth callback");
        }

        if let Some(auth_code) = code {
            let html = render_callback_html(
                true,
                "¡Spotify vinculado exitosamente con Neovim! Ya puedes cerrar esta pestaña y regresar a LazyVim.",
            );
            let _ = write_http_html(&mut stream, "200 OK", &html).await;
            return Ok(auth_code);
        }

        let html = render_callback_html(false, "No se recibió el código de autorización.");
        let _ = write_http_html(&mut stream, "400 Bad Request", &html).await;
    }
}

async fn write_http_html(
    stream: &mut tokio::net::TcpStream,
    status: &str,
    html: &str,
) -> Result<()> {
    let resp = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{html}",
        html.len()
    );
    stream.write_all(resp.as_bytes()).await?;
    stream.flush().await?;
    Ok(())
}

fn render_callback_html(ok: bool, message: &str) -> String {
    let accent = if ok { "#1DB954" } else { "#F38BA8" };
    let title = if ok { "Conectado a spotify-nvim" } else { "Error de autenticación" };
    format!(
        r#"<!DOCTYPE html>
<html lang="es">
<head>
<meta charset="utf-8">
<title>{title}</title>
<style>
  body {{ background:#121212; color:#cdd6f4; font-family:system-ui,-apple-system,sans-serif; display:flex; align-items:center; justify-content:center; height:100vh; margin:0; }}
  .card {{ background:#181825; border:1px solid {accent}; border-radius:16px; padding:36px 44px; max-width:460px; text-align:center; box-shadow:0 16px 40px rgba(0,0,0,0.5); }}
  .badge {{ color:{accent}; font-size:44px; margin-bottom:12px; }}
  h1 {{ color:#ffffff; font-size:22px; margin:0 0 12px; }}
  p {{ color:#a6adc8; line-height:1.5; margin:0; font-size:15px; }}
</style>
</head>
<body>
  <div class="card">
    <div class="badge">{icon}</div>
    <h1>{title}</h1>
    <p>{message}</p>
  </div>
</body>
</html>"#,
        icon = if ok { "✓" } else { "✕" }
    )
}

pub fn now_epoch_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_rfc7636_pkce_challenge_vector() {
        // Official RFC 7636 Appendix B test vector:
        // verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"
        // S256 challenge = "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        let challenge = compute_code_challenge(verifier);
        assert_eq!(challenge, "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");
    }

    #[test]
    fn test_verifier_length_and_charset() {
        let v = generate_code_verifier();
        assert_eq!(v.len(), 64);
        assert!(v.bytes().all(|b| PKCE_CHARSET.contains(&b)));
    }

    #[test]
    fn test_rejects_localhost_redirect_uri() {
        let res = build_authorize_url(
            "abc123client",
            "http://localhost:8888/callback",
            "challenge",
            "state123",
        );
        assert!(res.is_err());

        let ok = build_authorize_url(
            "abc123client",
            "http://127.0.0.1:8888/callback",
            "challenge",
            "state123",
        )
        .unwrap();
        assert!(ok.contains("redirect_uri=http%3A%2F%2F127.0.0.1%3A8888%2Fcallback"));
        assert!(ok.contains("code_challenge_method=S256"));
    }
}
