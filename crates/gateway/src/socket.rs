use std::{
    io,
    pin::Pin,
    task::{Context, Poll},
};

use anyhow::{Context as AnyhowContext, Result};
use axum::extract::ws::{Message as ServerMessage, WebSocket};
use futures_util::{SinkExt, StreamExt};
use tokio::{
    io::{AsyncRead, AsyncWrite, ReadBuf},
    sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel},
};

use tokio_tungstenite::{connect_async, tungstenite::Message as ClientMessage};

pub(crate) async fn connect(url: &str) -> Result<WebSocketIo> {
    let (socket, _) = connect_async(url)
        .await
        .with_context(|| format!("failed to connect to {url}"))?;

    let (mut sender, mut receiver) = socket.split();
    let (input, input_receiver) = unbounded_channel();
    let (output, mut output_receiver) = unbounded_channel::<Vec<u8>>();

    tokio::spawn(async move {
        while let Some(message) = receiver.next().await {
            let Ok(ClientMessage::Binary(bytes)) = message else {
                continue;
            };

            if bytes.is_empty() {
                continue;
            }

            if input.send(bytes.to_vec()).is_err() {
                return;
            }
        }
    });

    tokio::spawn(async move {
        while let Some(bytes) = output_receiver.recv().await {
            if sender
                .send(ClientMessage::Binary(bytes.into()))
                .await
                .is_err()
            {
                return;
            }
        }
    });

    Ok(WebSocketIo {
        input: input_receiver,
        output,
        buffer: Vec::new(),
        offset: 0,
    })
}

pub(crate) async fn accept(socket: WebSocket) -> WebSocketIo {
    let (mut sender, mut receiver) = socket.split();
    let (input, input_receiver) = unbounded_channel();
    let (output, mut output_receiver) = unbounded_channel::<Vec<u8>>();

    tokio::spawn(async move {
        while let Some(message) = receiver.next().await {
            let Ok(ServerMessage::Binary(bytes)) = message else {
                continue;
            };

            if bytes.is_empty() {
                continue;
            }

            if input.send(bytes.to_vec()).is_err() {
                return;
            }
        }
    });
    tokio::spawn(async move {
        while let Some(bytes) = output_receiver.recv().await {
            if sender
                .send(ServerMessage::Binary(bytes.into()))
                .await
                .is_err()
            {
                return;
            }
        }
    });

    WebSocketIo {
        input: input_receiver,
        output,
        buffer: Vec::new(),
        offset: 0,
    }
}

pub(crate) struct WebSocketIo {
    input: UnboundedReceiver<Vec<u8>>,
    output: UnboundedSender<Vec<u8>>,
    buffer: Vec<u8>,
    offset: usize,
}

impl AsyncRead for WebSocketIo {
    fn poll_read(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        if self.offset < self.buffer.len() {
            let count = (self.buffer.len() - self.offset).min(buffer.remaining());
            buffer.put_slice(&self.buffer[self.offset..self.offset + count]);
            self.offset += count;

            return Poll::Ready(Ok(()));
        }

        match self.input.poll_recv(context) {
            Poll::Ready(Some(bytes)) => {
                self.buffer = bytes;
                self.offset = 0;
                self.poll_read(context, buffer)
            }
            Poll::Ready(None) => Poll::Ready(Ok(())),
            Poll::Pending => Poll::Pending,
        }
    }
}

impl AsyncWrite for WebSocketIo {
    fn poll_write(
        self: Pin<&mut Self>,
        _context: &mut Context<'_>,
        buffer: &[u8],
    ) -> Poll<io::Result<usize>> {
        self.output
            .send(buffer.to_vec())
            .map_err(|_| io::Error::other("WebSocket writer closed"))?;

        Poll::Ready(Ok(buffer.len()))
    }

    fn poll_flush(self: Pin<&mut Self>, _context: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }

    fn poll_shutdown(self: Pin<&mut Self>, _context: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}
