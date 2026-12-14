//! Media messages (image, video, audio, voice note, document).
//!
//! The media comes as a URL or base64. URLs are fetched on the WA runtime with
//! SSRF guards: http(s) only, every resolved address must be public (unless
//! `MERLIN_MEDIA_ALLOW_PRIVATE=1`), the connection is pinned to the checked
//! address, redirects are re-checked hop by hop, and the body is capped at
//! `MERLIN_MEDIA_MAX_MB` (default 64). The bytes are then encrypted and
//! uploaded to WhatsApp's CDN and the matching protobuf message is sent.

use super::instance::ConnState;
use super::{Manager, WaError};
use base64::Engine;
use serde_json::Value;
use std::net::{IpAddr, SocketAddr};
use std::sync::OnceLock;
use std::time::Duration;
use whatsapp_rust::UploadOptions;
use whatsapp_rust::download::MediaType;
use whatsapp_rust::waproto::protobuf::MessageField;
use whatsapp_rust::waproto::whatsapp as wa;

const MAX_REDIRECTS: usize = 3;
const FETCH_TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaKind {
    Image,
    Video,
    Audio,
    /// Voice note (push-to-talk). Must already be OGG/Opus.
    Ptt,
    Document,
}

impl MediaKind {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s.to_ascii_lowercase().as_str() {
            "image" => Self::Image,
            "video" => Self::Video,
            "audio" => Self::Audio,
            "ptt" | "voice" => Self::Ptt,
            "document" => Self::Document,
            _ => return None,
        })
    }

    fn label(self) -> &'static str {
        match self {
            Self::Image => "image",
            Self::Video => "video",
            Self::Audio => "audio",
            Self::Ptt => "ptt",
            Self::Document => "document",
        }
    }

    fn media_type(self) -> MediaType {
        match self {
            Self::Image => MediaType::Image,
            Self::Video => MediaType::Video,
            Self::Audio => MediaType::Audio,
            Self::Ptt => MediaType::Ptt,
            Self::Document => MediaType::Document,
        }
    }

    fn default_mime(self) -> &'static str {
        match self {
            Self::Image => "image/jpeg",
            Self::Video => "video/mp4",
            Self::Audio => "audio/mpeg",
            Self::Ptt => "audio/ogg; codecs=opus",
            Self::Document => "application/octet-stream",
        }
    }
}

pub struct MediaSpec {
    pub kind: MediaKind,
    /// `http(s)://` URL, a `data:` URI, or plain base64.
    pub source: String,
    pub mimetype: Option<String>,
    pub caption: Option<String>,
    pub file_name: Option<String>,
}

/// Largest accepted media, in bytes.
pub fn max_bytes() -> usize {
    static MAX: OnceLock<usize> = OnceLock::new();
    *MAX.get_or_init(|| {
        std::env::var("MERLIN_MEDIA_MAX_MB")
            .ok()
            .and_then(|v| v.parse::<usize>().ok())
            .filter(|&mb| mb > 0)
            .unwrap_or(64)
            * 1024
            * 1024
    })
}

/// Largest JSON body accepted by the media routes: base64 of the largest
/// media plus room for the other fields.
pub fn body_limit() -> usize {
    max_bytes() / 3 * 4 + 64 * 1024
}

fn allow_private() -> bool {
    static ALLOW: OnceLock<bool> = OnceLock::new();
    *ALLOW.get_or_init(|| {
        std::env::var("MERLIN_MEDIA_ALLOW_PRIVATE").is_ok_and(|v| v == "1" || v == "true")
    })
}

impl Manager {
    pub async fn send_media(
        &self,
        name: &str,
        to: &str,
        request: Value,
        spec: MediaSpec,
    ) -> Result<Value, WaError> {
        // Fail fast before downloading anything.
        let inst = self.get(name)?;
        if inst.state() != ConnState::Open {
            return Err(WaError::NotConnected);
        }
        let kind = spec.kind;
        let source = spec.source;
        let loaded = self
            .inner
            .rt
            .spawn(async move { load(&source).await })
            .await
            .map_err(|e| WaError::Internal(e.to_string()))?;
        let (data, found_mime) = match loaded {
            Ok(v) => v,
            Err(e) => {
                let e = WaError::BadRequest(e);
                self.record(
                    inst.name().clone(),
                    kind.label(),
                    to.to_owned(),
                    None,
                    request,
                    Err(&e),
                );
                return Err(e);
            }
        };
        let mime = spec
            .mimetype
            .filter(|m| !m.trim().is_empty())
            .or(found_mime)
            .or_else(|| {
                spec.file_name
                    .as_deref()
                    .and_then(mime_from_name)
                    .map(str::to_owned)
            })
            .unwrap_or_else(|| kind.default_mime().to_owned());
        let caption = spec.caption.filter(|c| !c.is_empty());
        let file_name = spec.file_name.filter(|f| !f.is_empty());

        self.send_with(name, to, kind.label(), request, move |c, j| async move {
            let up = c
                .upload(data, kind.media_type(), UploadOptions::default())
                .await
                .map_err(|e| format!("upload: {e}"))?;
            let msg = build(kind, up, mime, caption, file_name);
            c.send_message(j, msg).await.map_err(|e| e.to_string())
        })
        .await
    }
}

fn build(
    kind: MediaKind,
    up: whatsapp_rust::upload::UploadResponse,
    mime: String,
    caption: Option<String>,
    file_name: Option<String>,
) -> wa::Message {
    let mut m = wa::Message::default();
    macro_rules! common {
        ($x:expr) => {{
            $x.url = Some(up.url);
            $x.direct_path = Some(up.direct_path);
            $x.media_key = Some(up.media_key.to_vec());
            $x.file_enc_sha256 = Some(up.file_enc_sha256.to_vec());
            $x.file_sha256 = Some(up.file_sha256.to_vec());
            $x.file_length = Some(up.file_length);
            $x.media_key_timestamp = Some(up.media_key_timestamp);
            $x.mimetype = Some(mime);
        }};
    }
    match kind {
        MediaKind::Image => {
            let mut x = wa::message::ImageMessage::default();
            common!(x);
            x.caption = caption;
            m.image_message = MessageField::some(x);
        }
        MediaKind::Video => {
            let mut x = wa::message::VideoMessage::default();
            x.streaming_sidecar = up.streaming_sidecar.clone();
            common!(x);
            x.caption = caption;
            m.video_message = MessageField::some(x);
        }
        MediaKind::Audio | MediaKind::Ptt => {
            let mut x = wa::message::AudioMessage::default();
            x.streaming_sidecar = up.streaming_sidecar.clone();
            common!(x);
            x.ptt = Some(kind == MediaKind::Ptt);
            m.audio_message = MessageField::some(x);
        }
        MediaKind::Document => {
            let mut x = wa::message::DocumentMessage::default();
            common!(x);
            let name = file_name.unwrap_or_else(|| "file".into());
            x.title = Some(name.clone());
            x.file_name = Some(name);
            x.caption = caption;
            m.document_message = MessageField::some(x);
        }
    }
    m
}

/// Bytes plus the content type the source declared, if any.
async fn load(source: &str) -> Result<(Vec<u8>, Option<String>), String> {
    let s = source.trim();
    if s.is_empty() {
        return Err("media is required".into());
    }
    let lower = s.get(..8).unwrap_or(s).to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        return fetch(s).await;
    }
    if lower.starts_with("data:") {
        let (head, body) = s.split_once(',').ok_or("malformed data URI (no comma)")?;
        if !head.ends_with(";base64") {
            return Err("data URI must be base64".into());
        }
        let mime = head[5..head.len() - 7].trim();
        let data = decode_b64(body)?;
        return Ok((data, (!mime.is_empty()).then(|| mime.to_owned())));
    }
    Ok((decode_b64(s)?, None))
}

fn decode_b64(s: &str) -> Result<Vec<u8>, String> {
    // Rough pre-check so a huge payload is refused before decoding.
    if s.len() / 4 * 3 > max_bytes() + 3 {
        return Err(too_big());
    }
    let clean: String = s.chars().filter(|c| !c.is_ascii_whitespace()).collect();
    let data = base64::engine::general_purpose::STANDARD
        .decode(clean.as_bytes())
        .or_else(|_| base64::engine::general_purpose::STANDARD_NO_PAD.decode(clean.as_bytes()))
        .map_err(|_| "media is neither an http(s) URL nor valid base64".to_owned())?;
    if data.is_empty() {
        return Err("media is empty".into());
    }
    if data.len() > max_bytes() {
        return Err(too_big());
    }
    Ok(data)
}

fn too_big() -> String {
    format!(
        "media exceeds {} MB (MERLIN_MEDIA_MAX_MB)",
        max_bytes() / 1024 / 1024
    )
}

async fn fetch(start: &str) -> Result<(Vec<u8>, Option<String>), String> {
    let mut url = reqwest::Url::parse(start).map_err(|e| format!("invalid media URL: {e}"))?;
    for _ in 0..=MAX_REDIRECTS {
        let addr = resolve_checked(&url).await?;
        let host = url.host_str().unwrap_or_default().to_owned();
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(FETCH_TIMEOUT)
            .resolve(&host, addr)
            .build()
            .map_err(|e| e.to_string())?;
        let mut res = client
            .get(url.clone())
            .send()
            .await
            .map_err(|e| format!("media download failed: {}", e.without_url()))?;
        let status = res.status();
        if status.is_redirection() {
            let loc = res
                .headers()
                .get(reqwest::header::LOCATION)
                .and_then(|v| v.to_str().ok())
                .ok_or("media URL redirected without a Location")?;
            url = url.join(loc).map_err(|e| format!("bad redirect: {e}"))?;
            continue;
        }
        if !status.is_success() {
            return Err(format!("media download failed: HTTP {}", status.as_u16()));
        }
        if res
            .content_length()
            .is_some_and(|n| n as usize > max_bytes())
        {
            return Err(too_big());
        }
        let mime = res
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned)
            .filter(|m| !m.starts_with("application/octet-stream"))
            .or_else(|| mime_from_name(url.path()).map(str::to_owned));
        let mut data = Vec::new();
        while let Some(chunk) = res
            .chunk()
            .await
            .map_err(|e| format!("media download failed: {}", e.without_url()))?
        {
            if data.len() + chunk.len() > max_bytes() {
                return Err(too_big());
            }
            data.extend_from_slice(&chunk);
        }
        if data.is_empty() {
            return Err("media URL returned an empty body".into());
        }
        return Ok((data, mime));
    }
    Err(format!(
        "media URL redirected more than {MAX_REDIRECTS} times"
    ))
}

/// Resolve the URL's host and refuse internal addresses (SSRF guard).
async fn resolve_checked(url: &reqwest::Url) -> Result<SocketAddr, String> {
    if !matches!(url.scheme(), "http" | "https") {
        return Err("media URL must be http or https".into());
    }
    let host = url.host_str().ok_or("media URL has no host")?;
    let port = url.port_or_known_default().unwrap_or(443);
    let host = host.trim_start_matches('[').trim_end_matches(']');
    let addrs: Vec<SocketAddr> = tokio::net::lookup_host((host, port))
        .await
        .map_err(|_| "could not resolve media host".to_owned())?
        .collect();
    let first = *addrs.first().ok_or("could not resolve media host")?;
    if !allow_private() && addrs.iter().any(|a| !is_public(a.ip())) {
        return Err(
            "media URL points to a private or local address (set MERLIN_MEDIA_ALLOW_PRIVATE=1 to allow)"
                .into(),
        );
    }
    Ok(first)
}

/// Public unicast only. IPv6 is an allowlist (global unicast `2000::/3`),
/// so special-use ranges (Teredo, 6to4, NAT64, discard, site-local, …) are
/// refused by default; 6to4 is judged by the IPv4 it embeds.
fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_public_v4(v4),
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_public_v4(v4);
            }
            let s = v6.segments();
            // Only 2000::/3 is globally routed unicast.
            if s[0] & 0xe000 != 0x2000 {
                return false;
            }
            // 2001::/23 is IETF special-use (Teredo, benchmarking, ORCHID, …) and
            // 2001:db8::/32 is documentation. Refuse both.
            if s[0] == 0x2001 && (s[1] & 0xfe00 == 0 || s[1] == 0x0db8) {
                return false;
            }
            // 2002::/16 (6to4) embeds an IPv4 address in segments 1 and 2.
            if s[0] == 0x2002 {
                let [a, b] = [(s[1] >> 8) as u8, s[1] as u8];
                let [c, d] = [(s[2] >> 8) as u8, s[2] as u8];
                return is_public_v4(std::net::Ipv4Addr::new(a, b, c, d));
            }
            true
        }
    }
}

fn is_public_v4(v4: std::net::Ipv4Addr) -> bool {
    let o = v4.octets();
    !(v4.is_private()
        || v4.is_loopback()
        || v4.is_link_local()
        || v4.is_unspecified()
        || v4.is_broadcast()
        || v4.is_documentation()
        || v4.is_multicast()
        || o[0] == 0
        || (o[0] == 100 && (64..128).contains(&o[1])) // CGNAT 100.64/10
        || (o[0] == 192 && o[1] == 0 && o[2] == 0) // IETF protocol assignments
        || (o[0] == 192 && o[1] == 88 && o[2] == 99) // 6to4 relay anycast (deprecated)
        || (o[0] == 198 && (18..20).contains(&o[1])) // benchmarking 198.18/15
        || o[0] >= 240) // reserved and 255.255.255.255
}

fn mime_from_name(name: &str) -> Option<&'static str> {
    let ext = name.rsplit_once('.')?.1.to_ascii_lowercase();
    Some(match ext.as_str() {
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "mp4" => "video/mp4",
        "3gp" => "video/3gpp",
        "mov" => "video/quicktime",
        "mp3" => "audio/mpeg",
        "ogg" | "opus" => "audio/ogg; codecs=opus",
        "m4a" => "audio/mp4",
        "aac" => "audio/aac",
        "wav" => "audio/wav",
        "pdf" => "application/pdf",
        "txt" => "text/plain",
        "csv" => "text/csv",
        "zip" => "application/zip",
        "doc" => "application/msword",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xls" => "application/vnd.ms-excel",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "ppt" => "application/vnd.ms-powerpoint",
        "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    #[test]
    fn private_addresses_are_refused() {
        for bad in [
            "127.0.0.1",
            "10.0.0.1",
            "192.168.1.1",
            "172.16.0.1",
            "169.254.169.254",
            "100.64.0.1",
            "0.0.0.0",
            "::1",
            "fd00::1",
            "fe80::1",
            "::ffff:127.0.0.1",
            "64:ff9b::a00:1",
        ] {
            assert!(!is_public(ip(bad)), "{bad}");
        }
        // Special-use IPv6 that embeds or routes to internal space.
        for bad in [
            "2002:7f00:0001::1", // 6to4 wrapping 127.0.0.1
            "2002:0a00:0001::1", // 6to4 wrapping 10.0.0.1
            "2001::1",           // Teredo
            "2001:db8::1",       // documentation
            "100::1",            // discard
            "fec0::1",           // site-local
            "64:ff9b::a00:1",    // NAT64 to 10.0.0.1
            "::a00:1",           // IPv4-compatible 10.0.0.1
        ] {
            assert!(!is_public(ip(bad)), "{bad}");
        }
        for bad in ["198.18.0.1", "192.88.99.1"] {
            assert!(!is_public(ip(bad)), "{bad}");
        }
        for good in [
            "8.8.8.8",
            "1.1.1.1",
            "2606:4700:4700::1111",
            "2002:0808:0808::1",
        ] {
            assert!(is_public(ip(good)), "{good}");
        }
    }

    #[tokio::test]
    async fn sources_decode_or_are_refused() {
        assert_eq!(load("aGVsbG8=").await.unwrap(), (b"hello".to_vec(), None));
        assert_eq!(
            load("data:image/png;base64,aGVs bG8=").await.unwrap(),
            (b"hello".to_vec(), Some("image/png".into()))
        );
        assert!(load("not base64 !!").await.is_err());
        assert!(load("ftp://example.com/a").await.is_err());
        let e = load("http://127.0.0.1:1/x.png").await.unwrap_err();
        assert!(e.contains("private or local"), "{e}");
        let e = load("http://localhost:1/x.png").await.unwrap_err();
        assert!(e.contains("private or local"), "{e}");
    }

    #[test]
    fn mime_guess() {
        assert_eq!(mime_from_name("/a/b/Report.PDF"), Some("application/pdf"));
        assert_eq!(mime_from_name("noext"), None);
    }
}
