//! The DnsClient and NetAdapter cmdlets through a fixed script. The operation and its data travel
//! as JSON on standard input, so nothing from the caller is ever parsed as code.

use std::time::Duration;

use aidns_core::platform::{SysError, SysResult};
use base64::Engine;
use serde_json::{Value, json};

use crate::exec;

const SCRIPT: &str = r#"
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
$request = [Console]::In.ReadToEnd() | ConvertFrom-Json
$data = $request.data
function Emit($value) { ConvertTo-Json -InputObject $value -Depth 5 -Compress }
try {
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
    exit 1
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

/// Runs one operation and returns its JSON result.
pub fn call(op: &str, data: Value) -> SysResult<Value> {
    run(op, data, "")
}

fn run(op: &str, data: Value, prelude: &str) -> SysResult<Value> {
    let input = json!({ "op": op, "data": data }).to_string();
    let script = encoded(prelude);
    let args = [
        "-NoLogo",
        "-NoProfile",
        "-NonInteractive",
        "-ExecutionPolicy",
        "Bypass",
        "-EncodedCommand",
        script.as_str(),
    ];
    let out = exec::run(
        &powershell(),
        &args,
        Some(input.as_bytes()),
        Duration::from_secs(60),
    )
    .map_err(|e| SysError::Failed(e.to_string()))?;
    // The answer is the last line; anything a cmdlet writes to the host comes before it.
    let text = out.stdout.trim().lines().last().unwrap_or("").trim();
    if !out.success() {
        let reported = serde_json::from_str::<Value>(text)
            .ok()
            .and_then(|v| v["aidnsError"].as_str().map(str::to_string));
        return Err(SysError::Failed(match reported {
            Some(message) => format!("{op}: {message}"),
            None => out.describe(op),
        }));
    }
    if text.is_empty() {
        return Ok(Value::Null);
    }
    serde_json::from_str(text)
        .map_err(|e| SysError::Failed(format!("{op}: unreadable answer: {e}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs the operation through the real cmdlets with -WhatIf: Windows checks every parameter
    /// and type and changes nothing.
    fn what_if(op: &str, data: Value) {
        let prelude = "$PSDefaultParameterValues = @{ '*:WhatIf' = $true }
";
        if let Err(e) = run(op, data.clone(), prelude) {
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
