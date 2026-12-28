//! One local request at a time, addressed to a particular installed
//! terminal profile. The sandbox and preview never receive this socket.

use std::io::Read;
use std::os::fd::AsRawFd;
use std::os::unix::net::{UnixListener, UnixStream};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use otalk_kit::terminal_automation::{self, Intent};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{activation, profile::Profile, wire};

const WAIT: Duration = Duration::from_secs(150);
const LIMIT: u64 = 64 * 1024;

#[derive(Serialize, Deserialize)]
enum Request {
    Inventory,
    Commands,
    Keymap,
    Perform(Intent),
}

type Reply = std::result::Result<Value, String>;

pub fn listen(profile: &Profile) -> Result<()> {
    let guard = profile.lock("terminal-automation")?;
    guard.try_lock().context("This terminal profile is already open.")?;
    let path = profile.run()?.join("terminal");
    crate::profile::remove_socket(&path)?;
    let listener = UnixListener::bind(path)?;
    activation::until_quit(&listener, guard)?;
    std::thread::Builder::new().name("otalk-rex-request".into()).spawn(move || {
        for stream in listener.incoming() {
            let Ok(stream) = stream else { break };
            if wire::configure(&stream).is_err() {
                continue;
            }
            let result = dispatch(&stream);
            let _ = wire::send(&stream, &result);
        }
    })?;
    Ok(())
}

fn dispatch(stream: &UnixStream) -> Reply {
    let request = wire::receive(stream).map_err(|_| "Check the Rex request and its argument types.".to_owned())?;
    match request {
        Request::Inventory => serde_json::to_value(terminal_automation::inventory()?).map_err(|e| e.to_string()),
        Request::Commands => terminal_automation::command_report(),
        Request::Keymap => terminal_automation::keymap_report(),
        Request::Perform(intent) => {
            let (send, receive) = mpsc::sync_channel(1);
            let (signal, completion) = UnixStream::pair().map_err(|e| e.to_string())?;
            let until = Instant::now() + WAIT;
            let _submission = terminal_automation::submit_until(until, intent, move |result| {
                let _ = send.send(result);
                drop(signal);
            })?;
            // A lost caller withdraws outstanding prompts and pending edits.
            // Keep the handle alive until the provider has sent its outcome.
            wait_for_reply(stream, &completion, until + Duration::from_secs(2))?;
            let result = receive.try_recv().map_err(|_| "Rex stopped before it could reply.".to_owned())??;
            serde_json::to_value(result).map_err(|e| e.to_string())
        }
    }
}

fn wait_for_reply(caller: &UnixStream, completion: &UnixStream, until: Instant) -> Result<(), String> {
    // Each connection carries one request. The client can finish writing
    // and still read the reply, so only a full hangup cancels the request.
    let mut fds = [caller, completion].map(|stream| libc::pollfd { fd: stream.as_raw_fd(), events: 0, revents: 0 });
    loop {
        let remaining = until.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err("Rex didn’t finish in time. Check the workspace before trying again.".into());
        }
        let millis = remaining.as_millis().clamp(1, i32::MAX as u128) as i32;
        // SAFETY: Both streams outlive this call. The array has two writable entries.
        if unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as _, millis) } < 0 {
            let error = std::io::Error::last_os_error();
            if error.kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            return Err(error.to_string());
        }
        if fds[0].revents != 0 {
            return Err("The caller disconnected.".into());
        }
        if fds[1].revents != 0 {
            return Ok(());
        }
    }
}

fn read_intent(input: impl Read) -> Result<Intent> {
    let mut bytes = Vec::new();
    input.take(LIMIT + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= LIMIT, "Keep the Rex request within 64 KiB.");
    serde_json::from_slice(&bytes).map_err(|_| anyhow::anyhow!("Supply one Rex intent as JSON with the documented arguments."))
}

pub fn call(profile: &Profile, verb: &str) -> Result<Value> {
    let request = match verb {
        "inventory" => Request::Inventory,
        "commands" => Request::Commands,
        "keymap" => Request::Keymap,
        "perform" => Request::Perform(read_intent(std::io::stdin().lock())?),
        _ => anyhow::bail!("Unknown Rex command."),
    };
    let stream = UnixStream::connect(profile.run()?.join("terminal")).context("Open Rex in this OTalk profile first.")?;
    wire::configure(&stream)?;
    stream.set_read_timeout(Some(WAIT + Duration::from_secs(10)))?;
    wire::send(&stream, &request)?;
    wire::receive::<Reply>(&stream)?.map_err(anyhow::Error::msg)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caller_can_finish_writing_but_hangup_ends_the_wait() {
        let (caller, request) = UnixStream::pair().unwrap();
        let (sender, completion) = UnixStream::pair().unwrap();
        caller.shutdown(std::net::Shutdown::Write).unwrap();
        drop(sender);
        let until = Instant::now() + Duration::from_secs(2);
        wait_for_reply(&request, &completion, until).unwrap();
        let (_sender, pending) = UnixStream::pair().unwrap();
        assert!(wait_for_reply(&request, &pending, Instant::now()).unwrap_err().contains("in time"));
        drop(caller);
        assert!(wait_for_reply(&request, &pending, until).unwrap_err().contains("disconnected"));
    }

    #[test]
    fn accept_one_typed_intent_and_keep_input_out_of_errors() {
        let request = br#"{"intent":"GetRexSessionsIntent","onlyCurrent":true}"#;
        assert!(matches!(read_intent(request.as_slice()).unwrap(), Intent::GetRexSessionsIntent { only_current: true }));
        for malformed in
            [br#"{"intent":"GetRexSessionsIntent","unexpected":"private"}"#.as_slice(), br#"{"intent":"RunRexCommandIntent","command":"private"} {}"#.as_slice(), &vec![b' '; LIMIT as usize + 1]]
        {
            let err = read_intent(malformed).unwrap_err();
            assert!(!err.to_string().contains("private"));
        }
    }
}

/// The Rex CLI runs REX_APP with either no arguments or one absolute
/// local folder. Only use this convention when it points at this binary.
pub fn app_arguments(args: Vec<String>) -> Vec<String> {
    if !matches!(args.as_slice(), [] | [_]) || args.first().is_some_and(|p| !std::path::Path::new(p).is_absolute()) {
        return args;
    }
    let Some(program) = std::env::var_os("REX_APP") else { return args };
    let Ok(path) = std::fs::canonicalize(program) else { return args };
    if std::env::current_exe().ok().as_ref() != Some(&path) {
        return args;
    }
    let mut activation = Vec::new();
    if let Ok(root) = std::env::var("OLO_REX_PROFILE") {
        activation.extend(["--profile".into(), root]);
    }
    activation.extend(["open".into(), "rex".into()]);
    activation.extend(args);
    activation
}
