//! Reader, writer and inbound channel of one connection.

mod inbound;
mod reader;
mod writer;

#[allow(unused_imports, reason = "wired into the actor by a later task")]
pub(crate) use inbound::{ByteBudget, Inbound, weight};
#[allow(unused_imports, reason = "wired into the actor by a later task")]
pub(crate) use reader::{ReaderEnd, adaptive_frame_limit, run_reader};
#[allow(unused_imports, reason = "wired into the actor by a later task")]
pub(crate) use writer::{VoiceJob, WriterEnd, WriterJob, run_writer};

#[cfg(test)]
mod testutil {
    use mumble_bot_fake::{ConnId, FakeServer};
    use mumble_client::connection::{Connection, ConnectionOptions, Event};
    use mumble_client::handshake::{ClientInfo, Credentials};
    use mumble_client::message::Message;
    use mumble_client::tcp::FrameLimit;
    use tokio::io::DuplexStream;

    /// Logs a client in and consumes the `ServerConfig` that follows `ServerSync`.
    pub(super) async fn login(server: &FakeServer, limit: FrameLimit) -> (ConnId, Connection<DuplexStream>) {
        let (id, stream) = server.connect();
        let credentials = Credentials {
            username: "alice".to_owned(),
            ..Credentials::default()
        };
        let (mut connection, _) = Connection::from_stream_with_options(
            stream,
            &ClientInfo::default(),
            &credentials,
            ConnectionOptions::default().with_frame_limit(limit),
        )
        .await
        .unwrap();
        let Event::Message(message) = connection.next_event().await.unwrap() else {
            panic!("the connection ended");
        };
        assert!(matches!(*message, Message::ServerConfig(_)));
        (id, connection)
    }
}
