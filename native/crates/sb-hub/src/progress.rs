//! Observe bytes before WebSocket framing, including reads that leave a frame incomplete.
use axum::extract::ConnectInfo;
use axum::serve::{IncomingStream, Listener};
use std::io;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::{Duration, Instant};

#[derive(Clone, Debug, Default)]
pub struct Progress(Arc<Mutex<Option<Instant>>>);

impl Progress {
    pub fn track<T>(&self, io: T) -> Tracked<T> {
        Tracked(io, self.clone())
    }

    pub fn quiet(&self, limit: Duration) -> bool {
        self.0.lock().ok().and_then(|at| *at).is_none_or(|at| at.elapsed() >= limit)
    }
}

pub struct Tracked<T>(T, Progress);

impl<T: AsyncRead + Unpin> AsyncRead for Tracked<T> {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        let before = buf.filled().len();
        let result = Pin::new(&mut self.0).poll_read(cx, buf);
        if buf.filled().len() > before
            && let Ok(mut at) = self.1.0.lock()
        {
            *at = Some(Instant::now());
        }
        result
    }
}

impl<T: AsyncWrite + Unpin> AsyncWrite for Tracked<T> {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.0).poll_write(cx, buf)
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0).poll_shutdown(cx)
    }
}

struct Incoming(TcpListener);

#[derive(Clone, Debug)]
struct Peer(SocketAddr, Progress);

impl Listener for Incoming {
    type Io = Tracked<TcpStream>;
    type Addr = Peer;

    async fn accept(&mut self) -> (Self::Io, Peer) {
        let (io, addr) = Listener::accept(&mut self.0).await;
        let progress = Progress::default();
        (progress.track(io), Peer(addr, progress))
    }

    fn local_addr(&self) -> io::Result<Peer> {
        self.0.local_addr().map(|addr| Peer(addr, Progress::default()))
    }
}

impl axum::extract::connect_info::Connected<IncomingStream<'_, Incoming>> for Peer {
    fn connect_info(stream: IncomingStream<'_, Incoming>) -> Self {
        stream.remote_addr().clone()
    }
}

pub(crate) async fn serve(listener: TcpListener, router: axum::Router) -> io::Result<()> {
    let router = router.layer(axum::middleware::map_request(|mut req: axum::extract::Request| async move {
        if let Some(ConnectInfo(peer)) = req.extensions().get::<ConnectInfo<Peer>>().cloned() {
            req.extensions_mut().insert(ConnectInfo(peer.0));
            req.extensions_mut().insert(peer.1);
        }
        req
    }));
    axum::serve(Incoming(listener), router.into_make_service_with_connect_info::<Peer>()).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::StreamExt;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio_tungstenite::{WebSocketStream, tungstenite::protocol::Role};

    #[tokio::test]
    async fn route_sees_the_client_address_and_the_same_read_clock() {
        async fn peer(
            ConnectInfo(addr): ConnectInfo<SocketAddr>,
            axum::Extension(read): axum::Extension<Progress>,
        ) -> String {
            assert!(!read.quiet(Duration::from_secs(30)));
            addr.to_string()
        }
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(serve(listener, axum::Router::new().route("/", axum::routing::get(peer))));
        let mut client = TcpStream::connect(addr).await.unwrap();
        let expected = client.local_addr().unwrap().to_string();
        client.write_all(b"GET / HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n").await.unwrap();
        let mut reply = String::new();
        tokio::time::timeout(Duration::from_secs(5), client.read_to_string(&mut reply)).await.unwrap().unwrap();
        server.abort();
        assert_eq!(reply.split_once("\r\n\r\n").unwrap().1, expected);
    }

    #[tokio::test(start_paused = true)]
    async fn writes_and_eof_do_not_count_as_incoming_bytes() {
        let (mut peer, wire) = tokio::io::duplex(8);
        let progress = Progress::default();
        let mut link = progress.track(wire);
        peer.write_all(&[1]).await.unwrap();
        assert_eq!(link.read_u8().await.unwrap(), 1);
        tokio::time::advance(Duration::from_secs(30)).await;
        link.write_all(&[2]).await.unwrap();
        peer.shutdown().await.unwrap();
        assert_eq!(link.read(&mut [0]).await.unwrap(), 0);
        assert!(progress.quiet(Duration::from_secs(30)));
    }

    #[tokio::test(start_paused = true)]
    async fn slow_frame_then_silence() {
        let (mut writer, reader) = tokio::io::duplex(64);
        let progress = Progress::default();
        let mut ws = WebSocketStream::from_raw_socket(progress.track(reader), Role::Client, None).await;
        let limit = Duration::from_secs(30);
        writer.write_all(&[0x82, 9]).await.unwrap();
        for _ in 0..8 {
            writer.write_all(&[1]).await.unwrap();
            assert!(tokio::time::timeout(Duration::from_secs(5), ws.next()).await.is_err());
            assert!(!progress.quiet(limit));
        }
        writer.write_all(&[2]).await.unwrap();
        assert_eq!(ws.next().await.unwrap().unwrap().len(), 9);
        tokio::time::advance(limit).await;
        assert!(progress.quiet(limit));
    }
}
