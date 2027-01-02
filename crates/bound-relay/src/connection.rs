//! A connection to one server of Apple or Google: HTTP/2 over TLS. The relay connects to nothing else, and
//! to these only if its operator gave it a key for them.
use std::{sync::Arc, time::Duration};

use axum::{
    body::Bytes,
    http::{Request, Response},
};
use h2::client::SendRequest;
use rustls::{ClientConfig, RootCertStore, pki_types::ServerName};
use tokio::{net::TcpStream, time::Instant};
use tokio_rustls::TlsConnector;

const PORT: u16 = 443;
/// How long connecting, and then an answer, may take.
const LONGEST_STEP: Duration = Duration::from_secs(15);
/// A connection that stood still for longer may be dead without anyone knowing.
const LONGEST_IDLE: Duration = Duration::from_secs(10 * 60);
/// Longer answers aren't from them.
const MAX_ANSWER: usize = 16 * 1024;

/// It connects only once there's something to ask, and again if it has to.
pub struct Connection {
    /// Whose certificate it must be.
    host: String,
    /// Where it is.
    address: (String, u16),
    tls: TlsConnector,
    open: Option<(SendRequest<Bytes>, Instant)>,
}

impl Connection {
    /// To this host, which has to prove its name as to a browser.
    pub fn to(host: &str) -> Result<Self, String> {
        Self::with(host, (host, PORT), RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() })
    }

    /// For tests, to a server on this computer that plays this host.
    #[cfg(debug_assertions)]
    pub fn elsewhere(host: &str, port: u16, roots: RootCertStore) -> Result<Self, String> {
        Self::with(host, ("127.0.0.1", port), roots)
    }

    fn with(host: &str, address: (&str, u16), roots: RootCertStore) -> Result<Self, String> {
        // The provider is named, as another crate in the same build may bring its own.
        // This one lacks post-quantum key exchange. Nothing here has to stay secret for that long, and
        // it builds for the image with only a C compiler.
        #[allow(deprecated)]
        let tls = ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()));
        let mut tls = tls.with_safe_default_protocol_versions().map_err(|_| "TLS doesn't work")?.with_root_certificates(roots).with_no_client_auth();
        tls.alpn_protocols = vec![b"h2".to_vec()];
        Ok(Self { host: host.into(), address: (address.0.into(), address.1), tls: TlsConnector::from(Arc::new(tls)), open: None })
    }

    /// The URL of this path there.
    pub fn url(&self, path: &str) -> String {
        format!("https://{}{path}", self.host)
    }

    /// The next request goes over a new connection.
    pub fn close(&mut self) {
        self.open = None;
    }

    /// Sends a request and waits for the answer. Redirects aren't followed.
    pub async fn ask(&mut self, request: Request<String>) -> Result<Response<Vec<u8>>, String> {
        let (head, body) = request.into_parts();
        let mut connection = self.connect().await?;
        let exchange = async {
            let (answer, mut stream) = connection.send_request(Request::from_parts(head, ()), false)?;
            stream.send_data(body.into(), true)?;
            let (head, mut body) = answer.await?.into_parts();
            let mut all = Vec::new();
            while let Some(some) = body.data().await {
                let some = some?;
                body.flow_control().release_capacity(some.len())?;
                all.extend_from_slice(&some);
                if all.len() > MAX_ANSWER {
                    break;
                }
            }
            Ok::<_, h2::Error>(Response::from_parts(head, all))
        };
        let result = tokio::time::timeout(LONGEST_STEP, exchange).await;
        result.map_err(|_| "no answer in time")?.map_err(|_| "the connection broke".into())
    }

    /// The connection from before, or a new one.
    async fn connect(&mut self) -> Result<SendRequest<Bytes>, String> {
        if let Some((connection, used)) = self.open.take()
            && used.elapsed() < LONGEST_IDLE
            && let Ok(Ok(ready)) = tokio::time::timeout(LONGEST_STEP, connection.ready()).await
        {
            self.open = Some((ready.clone(), Instant::now()));
            return Ok(ready);
        }
        let connect = async {
            let name = ServerName::try_from(self.host.clone()).map_err(|_| "the name can't be used")?;
            let stream =
                TcpStream::connect((self.address.0.as_str(), self.address.1)).await.map_err(|error| format!("can't connect: {}", error.kind()))?;
            let stream = self.tls.connect(name, stream).await.map_err(|_| format!("TLS failed, or the certificate isn't for {}", self.host))?;
            if stream.get_ref().1.alpn_protocol() != Some(b"h2") {
                return Err("the server doesn't speak HTTP/2".to_owned());
            }
            let (sender, connection) = h2::client::handshake(stream).await.map_err(|_| "HTTP/2 failed")?;
            // It ends when the server closes it or when the last sender is dropped.
            tokio::spawn(connection);
            sender.ready().await.map_err(|_| "HTTP/2 failed".into())
        };
        let sender = tokio::time::timeout(LONGEST_STEP, connect).await.map_err(|_| "can't connect in time")??;
        self.open = Some((sender.clone(), Instant::now()));
        Ok(sender)
    }
}
