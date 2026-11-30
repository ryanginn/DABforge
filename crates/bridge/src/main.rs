//! The bridge as a program of its own, for the small machine at a transmitter.

use std::process::ExitCode;

use dabforge_bridge::Options;

const HELP: &str = "dabforge-bridge: the multiplex in as EDI, out as ETI over ZeroMQ, with a buffer between

  --edi URL         where the multiplex comes from: udp://:9000, udp://@239.1.2.3:9000 (multicast),
                    udp://192.168.1.2@239.1.2.3:9000 (on that interface) or tcp://host:9000
  --zmq ADDR        where modulators connect (default 0.0.0.0:9100)
  --buffer-ms N     how much of the multiplex waits here before it goes on (default 3000)
  --status ADDR     address of the status page, e.g. 0.0.0.0:9101
  --from ADDR       take datagrams from this address only (the mux), or \"first\": from the first
                    sender heard, until it is silent for 5 s (default: from anyone)
  --no-metadata     leave the time of each frame off the ZeroMQ messages

Every option can also be set in the environment: BRIDGE_EDI, BRIDGE_ZMQ, BRIDGE_BUFFER_MS,
BRIDGE_STATUS, BRIDGE_FROM, BRIDGE_NO_METADATA=1.";

fn main() -> ExitCode {
    let env = |k: &str| std::env::var(k).ok().filter(|v| !v.trim().is_empty());
    let mut edi = env("BRIDGE_EDI");
    let mut zmq = env("BRIDGE_ZMQ").unwrap_or_else(|| "0.0.0.0:9100".into());
    let mut buffer_ms: u32 = env("BRIDGE_BUFFER_MS").and_then(|v| v.parse().ok()).unwrap_or(3000);
    let mut status = env("BRIDGE_STATUS");
    let mut from = env("BRIDGE_FROM");
    let mut metadata = env("BRIDGE_NO_METADATA").is_none();
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        let mut value = |name: &str| args.next().ok_or_else(|| format!("{name} needs a value"));
        let r: Result<(), String> = match a.as_str() {
            "--edi" => value("--edi").map(|v| edi = Some(v)),
            "--zmq" => value("--zmq").map(|v| zmq = v),
            "--buffer-ms" => value("--buffer-ms").and_then(|v| v.parse().map(|n| buffer_ms = n).map_err(|_| format!("--buffer-ms: '{v}' is not a number"))),
            "--status" => value("--status").map(|v| status = Some(v)),
            "--from" => value("--from").map(|v| from = Some(v)),
            "--no-metadata" => {
                metadata = false;
                Ok(())
            }
            "-h" | "--help" => {
                println!("{HELP}");
                return ExitCode::SUCCESS;
            }
            other => Err(format!("unknown option {other}")),
        };
        if let Err(e) = r {
            eprintln!("{e}\n\n{HELP}");
            return ExitCode::from(2);
        }
    }
    let Some(edi) = edi else {
        eprintln!("--edi is missing: where does the multiplex come from?\n\n{HELP}");
        return ExitCode::from(2);
    };
    match dabforge_bridge::run(Options { edi, zmq, buffer_ms, metadata, from }, status) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("bridge: {e}");
            ExitCode::FAILURE
        }
    }
}
