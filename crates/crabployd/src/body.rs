//! A request body that streams a file in chunks, so backups of any size never sit in memory.

use std::io;
use std::path::Path;
use std::pin::Pin;
use std::task::{Context, Poll};

use bytes::Bytes;
use hyper::body::{Body, Frame, SizeHint};
use tokio::io::AsyncReadExt;
use tokio::sync::mpsc;

const CHUNK: usize = 256 * 1024;

/// Streams a file; its length is known up front, so the request carries a `Content-Length`.
pub struct FileBody {
    rx: mpsc::Receiver<io::Result<Bytes>>,
    len: u64,
    left: u64,
}

impl FileBody {
    pub async fn open(path: &Path) -> io::Result<Self> {
        let mut file = tokio::fs::File::open(path).await?;
        let len = file.metadata().await?.len();
        let (tx, rx) = mpsc::channel::<io::Result<Bytes>>(4);
        tokio::spawn(async move {
            loop {
                let mut buf = vec![0u8; CHUNK];
                match file.read(&mut buf).await {
                    Ok(0) => break,
                    Ok(n) => {
                        buf.truncate(n);
                        if tx.send(Ok(Bytes::from(buf))).await.is_err() {
                            break;
                        }
                    }
                    Err(e) => {
                        let _ = tx.send(Err(e)).await;
                        break;
                    }
                }
            }
        });
        Ok(Self { rx, len, left: len })
    }

    /// A body from bytes in memory (small objects such as a probe).
    pub fn from_bytes(data: Vec<u8>) -> Self {
        let len = data.len() as u64;
        let (tx, rx) = mpsc::channel(1);
        if !data.is_empty() {
            let _ = tx.try_send(Ok(Bytes::from(data)));
        }
        Self { rx, len, left: len }
    }

    pub fn len(&self) -> u64 {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
}

impl Body for FileBody {
    type Data = Bytes;
    type Error = io::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, io::Error>>> {
        match self.rx.poll_recv(cx) {
            Poll::Ready(Some(Ok(b))) => {
                self.left = self.left.saturating_sub(b.len() as u64);
                Poll::Ready(Some(Ok(Frame::data(b))))
            }
            Poll::Ready(Some(Err(e))) => Poll::Ready(Some(Err(e))),
            Poll::Ready(None) => Poll::Ready(None),
            Poll::Pending => Poll::Pending,
        }
    }

    fn is_end_stream(&self) -> bool {
        self.left == 0
    }

    fn size_hint(&self) -> SizeHint {
        SizeHint::with_exact(self.left)
    }
}
