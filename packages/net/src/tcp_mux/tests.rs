use super::*;

#[tokio::test]
async fn cancelling_channel_reservations_does_not_leak_media_budget() {
    let (stream, _peer) = tokio::io::duplex(1);
    let conn = TcpMuxConnection::new(stream, false, Vec::new());
    let mut send = conn.open_uni().await.unwrap();
    send.set_priority(-1).unwrap();
    let dt = Duration::from_millis(5);
    let full = conn
        .core
        .dgram_tx
        .reserve_many(conn.core.dgram_tx.max_capacity())
        .await
        .unwrap();
    let payload = Bytes::from_static(b"test");
    assert!(
        tokio::time::timeout(dt, conn.send_datagram_wait(payload.clone()))
            .await
            .is_err()
    );
    assert_eq!(conn.queued_media_bytes(), 0);
    drop(full);
    let full = conn
        .core
        .media_tx
        .reserve_many(conn.core.media_tx.max_capacity())
        .await
        .unwrap();
    assert!(
        tokio::time::timeout(dt, send.write_all(&payload))
            .await
            .is_err()
    );
    assert_eq!(conn.queued_media_bytes(), 0);
    drop(full);
    send.write_all(&payload).await.unwrap();
    conn.send_datagram_wait(payload).await.unwrap();
    assert_eq!(conn.queued_media_bytes(), 8);
}
