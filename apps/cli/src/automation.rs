use anyhow::{Context, ensure};
use removent_client::automation::{Connection, saved_hosts};
use removent_core::{DataPaths, Settings, identity};
use removent_proto::automation::{Failure, MAX_REQUEST_BYTES, Request};
use serde_json::{Value, json};
use std::io::{self, BufRead, Read, Write};
use tokio::sync::{mpsc, oneshot};

pub(super) enum Action {
    Hosts,
    Connect(String),
}

pub(super) async fn run(action: Action, paths: &DataPaths) -> anyhow::Result<()> {
    let settings = Settings::load_strict(paths)?;
    let identity = identity::load_or_create(paths, &settings.device_name)?;
    let saved_id = match action {
        Action::Hosts => return print(saved_hosts(paths, &identity)?),
        Action::Connect(saved_id) => saved_id,
    };
    let connection = tokio::select! {
        result = Connection::connect_saved(paths, &identity, &settings, &saved_id) => result?,
        result = tokio::signal::ctrl_c() => return interrupt(result),
    };
    let result = tokio::select! {
        result = serve(&connection) => result,
        result = tokio::signal::ctrl_c() => interrupt(result),
    };
    connection.disconnect().await;
    result
}

fn interrupt(result: io::Result<()>) -> anyhow::Result<()> {
    result?;
    Err(io::Error::from(io::ErrorKind::Interrupted).into())
}

async fn serve(connection: &Connection) -> anyhow::Result<()> {
    ensure!(
        connection.features() & removent_proto::feature_bits::AUTOMATION != 0,
        "Update the remote Removent host to support Computer Use"
    );
    let output = Output::start()?;
    output
        .write(json!({"status":"connected","shared_connection":connection.shared()}))
        .await?;
    // Async stdin uses an uncancellable runtime blocking task. A dedicated
    // thread lets Ctrl-C close the connection even while a terminal waits for a line.
    let (sender, mut receiver) = mpsc::channel(1);
    std::thread::Builder::new()
        .name("removent-cli-input".into())
        .spawn(move || {
            let mut input = io::stdin().lock();
            loop {
                let mut line = Vec::new();
                let read = (&mut input)
                    .take(MAX_REQUEST_BYTES as u64 + 1)
                    .read_until(b'\n', &mut line);
                match read {
                    Ok(0) => break,
                    Ok(n) if n <= MAX_REQUEST_BYTES => {
                        if sender.blocking_send(Ok(line)).is_err() {
                            break;
                        }
                    }
                    Ok(_) => {
                        let _ = sender.blocking_send(Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "Automation request exceeds 128 KiB",
                        )));
                        break;
                    }
                    Err(error) => {
                        let _ = sender.blocking_send(Err(error));
                        break;
                    }
                }
            }
        })?;
    loop {
        let line = tokio::select! {
            line = receiver.recv() => line,
            _ = connection.wait_for_owned_close() => {
                output.write(json!({"status":"disconnected"})).await?;
                return Ok(());
            }
        };
        let Some(line) = line else { break };
        let line = line?;
        if line.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        let Ok(request) = serde_json::from_slice::<Request>(&line) else {
            output.write(
                json!({"error":Failure::new("invalid_argument","Expected one automation request as JSON on each line")}),
            ).await?;
            continue;
        };
        let result = match request.validate() {
            Err(error) => Err(error),
            Ok(()) => match connection.call(&request).await {
                Ok(response) => response.result,
                Err(_) if request.command.mutates() => Err(Failure::new(
                    "outcome_unknown",
                    "Transport interrupted; do not repeat a mutation with a new operation ID",
                )),
                Err(_) => Err(Failure::new(
                    "unavailable",
                    "Cannot read the remote automation response",
                )),
            },
        };
        output
            .write(match result {
                Ok(value) => json!({"operation_id":request.operation_id,"result":value}),
                Err(error) => json!({"operation_id":request.operation_id,"error":error}),
            })
            .await?;
    }
    Ok(())
}

type OutputLine = (Value, oneshot::Sender<anyhow::Result<()>>);

struct Output(mpsc::Sender<OutputLine>);

impl Output {
    fn start() -> anyhow::Result<Self> {
        let (sender, mut receiver) = mpsc::channel::<OutputLine>(1);
        // A full output pipe must not block Ctrl-C or transport shutdown on
        // the async task. Wait for each flush without queuing more screenshots.
        std::thread::Builder::new()
            .name("removent-cli-output".into())
            .spawn(move || {
                while let Some((value, reply)) = receiver.blocking_recv() {
                    let result = print(value);
                    let failed = result.is_err();
                    if reply.send(result).is_err() || failed {
                        break;
                    }
                }
            })?;
        Ok(Self(sender))
    }

    async fn write(&self, value: Value) -> anyhow::Result<()> {
        let (reply, flushed) = oneshot::channel();
        self.0
            .send((value, reply))
            .await
            .map_err(|_| anyhow::anyhow!("Automation output closed"))?;
        flushed.await.context("Automation output closed")?
    }
}

fn print(value: Value) -> anyhow::Result<()> {
    let mut out = io::stdout().lock();
    serde_json::to_writer(&mut out, &value).context("Write automation response")?;
    out.write_all(b"\n")?;
    out.flush()?;
    Ok(())
}
