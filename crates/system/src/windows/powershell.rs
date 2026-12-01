//! The DnsClient and NetAdapter cmdlets through a fixed script. The operation and its data travel
//! as JSON on standard input, so nothing from the caller is ever parsed as code. One PowerShell
//! serves a whole run: starting it and loading the cmdlets takes most of a second each time.

use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::Mutex;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use aidns_core::platform::{SysError, SysResult};
use base64::Engine;
use serde_json::{Value, json};

const SCRIPT: &str = r#"
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
function Emit($value) { [Console]::Out.WriteLine('aidns:' + (ConvertTo-Json -InputObject $value -Depth 5 -Compress)) }
while ($null -ne ($line = [Console]::In.ReadLine())) {
    try {
    $request = $line | ConvertFrom-Json
    $data = $request.data
    switch ($request.op) {
        'set_dns' {
            if (@($data.servers).Count -eq 0) { $null = Set-DnsClientServerAddress -InterfaceIndex $data.index -ResetServerAddresses }
            else { $null = Set-DnsClientServerAddress -InterfaceIndex $data.index -ServerAddresses @($data.servers) }
            Emit $true
        }
        'ipv6' {
            $adapter = Get-NetAdapter -IncludeHidden | Where-Object { $_.InterfaceGuid -eq $data.guid } | Select-Object -First 1
            if ($null -eq $adapter) { throw "adapter $($data.guid) not found" }
            $name = [Management.Automation.WildcardPattern]::Escape($adapter.Name)
            if ($data.enabled) { $null = Enable-NetAdapterBinding -Name $name -ComponentID ms_tcpip6 -IncludeHidden }
            else { $null = Disable-NetAdapterBinding -Name $name -ComponentID ms_tcpip6 -IncludeHidden }
            Emit $true
        }
        'nrpt_list' {
            Emit @(Get-DnsClientNrptRule | ForEach-Object { @{ Name = $_.Name; Namespace = @($_.Namespace); NameServers = @($_.NameServers | ForEach-Object { "$_" }); Comment = [string]$_.Comment } })
        }
        'nrpt_add' {
            $rule = Add-DnsClientNrptRule -Namespace @($data.namespaces) -NameServers @($data.servers) -Comment $data.comment -PassThru
            Emit ([string]$rule.Name)
        }
        'nrpt_remove' { $null = Remove-DnsClientNrptRule -Name $data.name -Force; Emit $true }
        'doh_list' {
            Emit @(Get-DnsClientDohServerAddress | ForEach-Object { @{ ServerAddress = [string]$_.ServerAddress; DohTemplate = [string]$_.DohTemplate; AllowFallbackToUdp = [bool]$_.AllowFallbackToUdp } })
        }
        'doh_add' {
            $null = Add-DnsClientDohServerAddress -ServerAddress $data.address -DohTemplate $data.template -AllowFallbackToUdp ([bool]$data.fallback) -AutoUpgrade $true
            Emit $true
        }
        'doh_remove' { $null = Remove-DnsClientDohServerAddress -ServerAddress $data.address; Emit $true }
        'flush' { $null = Clear-DnsClientCache; Emit $true }
        default { throw "unknown operation $($request.op)" }
    }
    }
    catch {
        Emit @{ aidnsError = $_.Exception.Message }
    }
}
"#;

fn encoded(prelude: &str) -> String {
    let script = format!("{prelude}{SCRIPT}");
    let utf16: Vec<u8> = script.encode_utf16().flat_map(u16::to_le_bytes).collect();
    base64::engine::general_purpose::STANDARD.encode(utf16)
}

fn powershell() -> String {
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into());
    format!("{root}\\System32\\WindowsPowerShell\\v1.0\\powershell.exe")
}

const LIMIT: Duration = Duration::from_secs(60);

/// A running PowerShell that answers one request per line.
struct Session {
    child: Child,
    input: ChildStdin,
    output: Receiver<String>,
}

impl Session {
    fn start(prelude: &str) -> std::io::Result<Session> {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let script = encoded(prelude);
        let mut child = Command::new(powershell())
            .args([
                "-NoLogo",
                "-NoProfile",
                "-NonInteractive",
                "-ExecutionPolicy",
                "Bypass",
                "-EncodedCommand",
                script.as_str(),
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let (Some(input), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            return Err(std::io::Error::other("no pipes"));
        };
        let (sender, output) = channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).split(b'\n').map_while(Result::ok) {
                if sender
                    .send(String::from_utf8_lossy(&line).into_owned())
                    .is_err()
                {
                    break;
                }
            }
        });
        Ok(Session {
            child,
            input,
            output,
        })
    }

    fn alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    /// The answer carries a mark; anything a cmdlet writes to the host comes without it.
    fn ask(&mut self, request: &str, limit: Duration) -> std::io::Result<String> {
        writeln!(self.input, "{request}")?;
        self.input.flush()?;
        let started = Instant::now();
        loop {
            let line = self
                .output
                .recv_timeout(limit.saturating_sub(started.elapsed()))
                .map_err(|_| std::io::Error::other("PowerShell did not answer"))?;
            if let Some(answer) = line.trim().strip_prefix("aidns:") {
                return Ok(answer.to_string());
            }
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

static SESSION: Mutex<Option<Session>> = Mutex::new(None);

/// Ends the PowerShell kept between calls; the next call starts a new one.
pub fn release() {
    SESSION
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .take();
}

/// Runs one operation and returns its JSON result.
pub fn call(op: &str, data: Value) -> SysResult<Value> {
    let mut kept = SESSION
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    run(&mut kept, "", op, data)
}

fn run(kept: &mut Option<Session>, prelude: &str, op: &str, data: Value) -> SysResult<Value> {
    let failed = |what: String| SysError::Failed(format!("{op}: {what}"));
    let request = json!({ "op": op, "data": data }).to_string();
    let running = kept.take().and_then(|mut s| s.alive().then_some(s));
    let mut session = match running {
        Some(session) => session,
        None => Session::start(prelude).map_err(|e| failed(e.to_string()))?,
    };
    // A request is never sent twice: a change that got no answer may still have been made.
    let answer = session
        .ask(&request, LIMIT)
        .map_err(|e| failed(e.to_string()))?;
    *kept = Some(session);
    let value: Value =
        serde_json::from_str(&answer).map_err(|e| failed(format!("unreadable answer: {e}")))?;
    match value["aidnsError"].as_str() {
        Some(message) => Err(failed(message.to_string())),
        None => Ok(value),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs the operation through the real cmdlets with -WhatIf: Windows checks every parameter
    /// and type and changes nothing.
    fn what_if(op: &str, data: Value) {
        let prelude = "$PSDefaultParameterValues = @{ '*:WhatIf' = $true }
";
        if let Err(e) = run(&mut None, prelude, op, data.clone()) {
            panic!("{op} {data}: {e}");
        }
    }

    #[test]
    fn every_changing_operation_is_accepted_by_windows() {
        let adapter = crate::windows::native::adapters()
            .unwrap()
            .into_iter()
            .find(|a| a.gateway_v4)
            .expect("an adapter with a gateway");
        let guid = adapter.guid;
        what_if("ipv6", json!({ "guid": guid, "enabled": false }));
        what_if("ipv6", json!({ "guid": guid, "enabled": true }));
        what_if(
            "set_dns",
            json!({ "index": adapter.index, "servers": ["203.0.113.7", "203.0.113.8"] }),
        );
        what_if("set_dns", json!({ "index": adapter.index, "servers": [] }));
        what_if(
            "nrpt_add",
            json!({ "namespaces": ["zz-aidns-test.invalid", ".zz-aidns-test.invalid"], "servers": ["203.0.113.7"], "comment": "AIDNSTEST" }),
        );
        what_if(
            "doh_add",
            json!({ "address": "203.0.113.7", "template": "https://zz.invalid/dns-query", "fallback": true }),
        );
        what_if("flush", json!({}));
    }

    #[test]
    fn one_powershell_serves_many_calls() {
        let mut kept = None;
        run(&mut kept, "", "nrpt_list", json!({})).unwrap();
        let first = kept.as_ref().unwrap().child.id();
        let started = Instant::now();
        for _ in 0..8 {
            run(&mut kept, "", "nrpt_list", json!({})).unwrap();
        }
        assert!(
            started.elapsed() < Duration::from_secs(4),
            "{:?}",
            started.elapsed()
        );
        // An error does not end it.
        run(&mut kept, "", "unknown", json!({})).unwrap_err();
        assert_eq!(kept.as_ref().unwrap().child.id(), first);
        // One that died is replaced.
        kept.as_mut().unwrap().child.kill().unwrap();
        kept.as_mut().unwrap().child.wait().unwrap();
        run(&mut kept, "", "nrpt_list", json!({})).unwrap();
        assert_ne!(kept.as_ref().unwrap().child.id(), first);
    }

    #[test]
    fn a_silent_powershell_is_given_up_on() {
        let mut session = Session::start("Start-Sleep -Seconds 30\n").unwrap();
        assert!(session.ask("{}", Duration::from_millis(300)).is_err());
        release();
        call("nrpt_list", json!({})).unwrap();
        release();
    }

    #[test]
    fn reads_and_reports_errors() {
        assert!(call("nrpt_list", json!({})).unwrap().is_array());
        let error = call("unknown", json!({})).unwrap_err();
        assert!(error.to_string().contains("unknown operation"), "{error}");
        assert!(
            call(
                "nrpt_remove",
                json!({ "name": "{00000000-0000-0000-0000-000000000000}" })
            )
            .is_err()
        );
    }
}
