//! DNS client and adapter settings through CIM (WMI over COM): the same classes the DnsClient and
//! NetAdapter cmdlets use, without starting PowerShell.

use std::mem::ManuallyDrop;
use std::sync::mpsc::channel;
use std::time::Duration;

use aidns_core::platform::{SysError, SysResult};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
    CoSetProxyBlanket, CoUninitialize, EOAC_NONE, RPC_C_AUTHN_LEVEL_CALL,
    RPC_C_IMP_LEVEL_IMPERSONATE, SAFEARRAY,
};
use windows::Win32::System::Ole::{
    SafeArrayCreateVector, SafeArrayGetElement, SafeArrayGetLBound, SafeArrayGetUBound,
    SafeArrayPutElement,
};
use windows::Win32::System::Rpc::{RPC_C_AUTHN_WINNT, RPC_C_AUTHZ_NONE};
use windows::Win32::System::Variant::{
    VARENUM, VARIANT, VARIANT_0, VARIANT_0_0, VARIANT_0_0_0, VT_ARRAY, VT_BSTR, VT_UNKNOWN,
};
use windows::Win32::System::Wmi::{
    IEnumWbemClassObject, IWbemClassObject, IWbemContext, IWbemLocator, IWbemServices,
    WBEM_FLAG_CREATE_ONLY, WBEM_FLAG_FORWARD_ONLY, WBEM_FLAG_RETURN_IMMEDIATELY,
    WBEM_FLAG_RETURN_WBEM_COMPLETE, WBEM_FLAG_UPDATE_ONLY, WBEM_GENERIC_FLAG_TYPE, WBEM_INFINITE,
    WbemContext, WbemLocator,
};
use windows::core::{BSTR, IUnknown, Interface, PCWSTR, Result};

const LIMIT: Duration = Duration::from_secs(60);
const STANDARD: &str = "ROOT\\StandardCimv2";
const DNS: &str = "ROOT\\Microsoft\\Windows\\DNS";

pub struct Rule {
    pub name: String,
    pub namespaces: Vec<String>,
    pub servers: Vec<String>,
    pub comment: String,
}

pub struct Doh {
    pub address: String,
    pub template: String,
    pub fallback: bool,
}

/// Runs the work on a thread of its own with COM ready; a call that hangs is given up on.
fn on_thread<T: Send + 'static>(
    what: &'static str,
    work: impl FnOnce() -> Result<T> + Send + 'static,
) -> SysResult<T> {
    let (sender, receiver) = channel();
    std::thread::spawn(move || {
        // SAFETY: a new thread joins the multithreaded apartment once and leaves it at the end.
        let init = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        let result = work().map_err(|e| format!("{} ({:#010x})", e.message(), e.code().0));
        let _ = sender.send(result);
        if init.is_ok() {
            // SAFETY: every COM object of this thread is gone by now.
            unsafe { CoUninitialize() };
        }
    });
    receiver
        .recv_timeout(LIMIT)
        .map_err(|_| SysError::Failed(format!("{what}: Windows did not answer")))?
        .map_err(|e| SysError::Failed(format!("{what}: {e}")))
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}

fn connect(namespace: &str) -> Result<IWbemServices> {
    // SAFETY: plain COM calls with valid arguments on a thread that joined an apartment.
    unsafe {
        let locator: IWbemLocator = CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER)?;
        let empty = BSTR::new();
        let services = locator.ConnectServer(
            &BSTR::from(namespace),
            &empty,
            &empty,
            &empty,
            0,
            &empty,
            None,
        )?;
        CoSetProxyBlanket(
            &services,
            RPC_C_AUTHN_WINNT,
            RPC_C_AUTHZ_NONE,
            PCWSTR::null(),
            RPC_C_AUTHN_LEVEL_CALL,
            RPC_C_IMP_LEVEL_IMPERSONATE,
            None,
            EOAC_NONE,
        )?;
        Ok(services)
    }
}

/// Operation options, as the cmdlets pass them.
fn options(values: &[(&str, VARIANT)]) -> Result<IWbemContext> {
    // SAFETY: plain COM calls; the names are NUL-terminated and outlive the calls.
    unsafe {
        let context: IWbemContext = CoCreateInstance(&WbemContext, None, CLSCTX_INPROC_SERVER)?;
        for (name, value) in values {
            let name = wide(name);
            context.SetValue(PCWSTR(name.as_ptr()), 0, value)?;
        }
        Ok(context)
    }
}

fn query(
    services: &IWbemServices,
    wql: &str,
    context: Option<&IWbemContext>,
) -> Result<Vec<IWbemClassObject>> {
    // SAFETY: plain COM calls; Next fills at most the one slot it is given.
    unsafe {
        let rows: IEnumWbemClassObject = services.ExecQuery(
            &BSTR::from("WQL"),
            &BSTR::from(wql),
            WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY,
            context,
        )?;
        let mut found = Vec::new();
        loop {
            let mut row = [None];
            let mut returned = 0;
            rows.Next(WBEM_INFINITE, &mut row, &mut returned).ok()?;
            match row[0].take() {
                Some(object) if returned > 0 => found.push(object),
                _ => break,
            }
        }
        Ok(found)
    }
}

/// A WQL string literal.
fn quoted(text: &str) -> String {
    format!("'{}'", text.replace('\\', "\\\\").replace('\'', "\\'"))
}

fn get(object: &IWbemClassObject, name: &str) -> Result<VARIANT> {
    let name = wide(name);
    let mut value = VARIANT::default();
    // SAFETY: the name is NUL-terminated; the value is owned and cleared by VARIANT's Drop.
    unsafe { object.Get(PCWSTR(name.as_ptr()), 0, &mut value, None, None)? };
    Ok(value)
}

fn put(object: &IWbemClassObject, name: &str, value: &VARIANT) -> Result<()> {
    let name = wide(name);
    // SAFETY: the name is NUL-terminated; Put copies the value.
    unsafe { object.Put(PCWSTR(name.as_ptr()), 0, value, 0) }
}

fn text(object: &IWbemClassObject, name: &str) -> String {
    get(object, name)
        .ok()
        .and_then(|v| BSTR::try_from(&v).ok())
        .map(|b| b.display().to_string())
        .unwrap_or_default()
}

fn flag(object: &IWbemClassObject, name: &str) -> Option<bool> {
    get(object, name).ok().and_then(|v| bool::try_from(&v).ok())
}

fn array_variant(kind: VARENUM, array: *mut SAFEARRAY) -> VARIANT {
    VARIANT {
        Anonymous: VARIANT_0 {
            Anonymous: ManuallyDrop::new(VARIANT_0_0 {
                vt: VARENUM(VT_ARRAY.0 | kind.0),
                wReserved1: 0,
                wReserved2: 0,
                wReserved3: 0,
                Anonymous: VARIANT_0_0_0 { parray: array },
            }),
        },
    }
}

fn strings_variant(items: &[String]) -> Result<VARIANT> {
    let count = u32::try_from(items.len()).unwrap_or(u32::MAX);
    // SAFETY: the array has `count` slots; PutElement copies each string, and the VARIANT owns
    // the array from here on, so it is freed exactly once.
    unsafe {
        let array = SafeArrayCreateVector(VT_BSTR, 0, count);
        if array.is_null() {
            return Err(windows::core::Error::from_hresult(
                windows::Win32::Foundation::E_OUTOFMEMORY,
            ));
        }
        let value = array_variant(VT_BSTR, array);
        for (index, item) in (0i32..).zip(items) {
            let item = BSTR::from(item.as_str());
            SafeArrayPutElement(array, &index, item.as_ptr().cast())?;
        }
        Ok(value)
    }
}

fn array_of(value: &VARIANT, kind: VARENUM) -> Option<*mut SAFEARRAY> {
    // SAFETY: the union field is read only when the type says it holds an array.
    unsafe {
        let inner = &value.Anonymous.Anonymous;
        (inner.vt.0 == VT_ARRAY.0 | kind.0 && !inner.Anonymous.parray.is_null())
            .then_some(inner.Anonymous.parray)
    }
}

fn bounds(array: *mut SAFEARRAY) -> std::ops::Range<i32> {
    // SAFETY: the array comes from a live VARIANT.
    unsafe {
        match (SafeArrayGetLBound(array, 1), SafeArrayGetUBound(array, 1)) {
            (Ok(low), Ok(high)) => low..high.saturating_add(1),
            _ => 0..0,
        }
    }
}

fn strings(object: &IWbemClassObject, name: &str) -> Vec<String> {
    let Ok(value) = get(object, name) else {
        return Vec::new();
    };
    if let Some(array) = array_of(&value, VT_BSTR) {
        return bounds(array)
            .filter_map(|index| {
                let mut item = BSTR::new();
                // SAFETY: GetElement copies the string into the owned BSTR.
                unsafe { SafeArrayGetElement(array, &index, (&raw mut item).cast()) }.ok()?;
                Some(item.display().to_string())
            })
            .collect();
    }
    BSTR::try_from(&value)
        .map(|b| vec![b.display().to_string()])
        .unwrap_or_default()
}

/// Embedded instances: a single one or an array of them.
fn objects(value: &VARIANT) -> Vec<IWbemClassObject> {
    if let Some(array) = array_of(value, VT_UNKNOWN) {
        return bounds(array)
            .filter_map(|index| {
                let mut item: Option<IUnknown> = None;
                // SAFETY: GetElement adds a reference that the owned Option releases.
                unsafe { SafeArrayGetElement(array, &index, (&raw mut item).cast()) }.ok()?;
                item?.cast().ok()
            })
            .collect();
    }
    IUnknown::try_from(value)
        .ok()
        .and_then(|u| u.cast().ok())
        .into_iter()
        .collect()
}

/// Calls a static method of a class; `inputs` sets its parameters.
fn call_static(
    services: &IWbemServices,
    class: &str,
    method: &str,
    inputs: &[(&str, VARIANT)],
) -> Result<Option<IWbemClassObject>> {
    let class_name = BSTR::from(class);
    let method_name = wide(method);
    // SAFETY: plain COM calls; the out pointers point at owned Options.
    unsafe {
        let mut definition = None;
        services.GetObject(
            &class_name,
            WBEM_FLAG_RETURN_WBEM_COMPLETE,
            None,
            Some(&mut definition),
            None,
        )?;
        let definition: IWbemClassObject = definition.ok_or_else(|| {
            windows::core::Error::from_hresult(windows::Win32::Foundation::E_POINTER)
        })?;
        let mut signature = None;
        let mut unused = None;
        definition.GetMethod(PCWSTR(method_name.as_ptr()), 0, &mut signature, &mut unused)?;
        // Some providers fail the call when a method with parameters gets none at all.
        let parameters = match signature {
            Some(signature) => {
                let parameters = signature.SpawnInstance(0)?;
                for (name, value) in inputs {
                    put(&parameters, name, value)?;
                }
                Some(parameters)
            }
            None => None,
        };
        let mut output = None;
        services.ExecMethod(
            &class_name,
            &BSTR::from(method),
            WBEM_FLAG_RETURN_WBEM_COMPLETE,
            None,
            parameters.as_ref(),
            Some(&mut output),
            None,
        )?;
        Ok(output)
    }
}

fn path(object: &IWbemClassObject) -> BSTR {
    BSTR::from(text(object, "__PATH"))
}

pub fn set_dns(index: u32, servers: Vec<String>) -> SysResult<()> {
    on_thread("set_dns", move || {
        let services = connect(STANDARD)?;
        let option = if servers.is_empty() {
            ("ResetServerAddresses", VARIANT::from(true))
        } else {
            ("ServerAddresses", strings_variant(&servers)?)
        };
        let context = options(&[option])?;
        let wql =
            format!("SELECT * FROM MSFT_DNSClientServerAddress WHERE InterfaceIndex = {index}");
        let found = query(&services, &wql, None)?;
        if found.is_empty() {
            return Err(windows::core::Error::new(
                windows::Win32::Foundation::E_INVALIDARG,
                format!("no DNS settings for interface {index}"),
            ));
        }
        for instance in found {
            // SAFETY: plain COM call with a live instance and context.
            unsafe {
                services.PutInstance(
                    &instance,
                    WBEM_GENERIC_FLAG_TYPE(WBEM_FLAG_UPDATE_ONLY.0),
                    &context,
                    None,
                )?;
            }
        }
        Ok(())
    })
}

/// Turns the IPv6 binding of an adapter on or off; the adapter is found by its GUID, name or
/// description because the binding class has no GUID property of its own.
pub fn set_ipv6(guid: String, name: String, description: String, enabled: bool) -> SysResult<()> {
    on_thread("ipv6", move || {
        let services = connect(STANDARD)?;
        let context = options(&[("IncludeHidden", VARIANT::from(true))])?;
        let bindings = query(
            &services,
            "SELECT * FROM MSFT_NetAdapterBindingSettingData WHERE ComponentID = 'ms_tcpip6'",
            Some(&context),
        )?;
        let guid = guid.to_ascii_lowercase();
        let binding = bindings
            .iter()
            .find(|b| text(b, "InstanceID").to_ascii_lowercase().contains(&guid))
            .or_else(|| {
                bindings
                    .iter()
                    .find(|b| text(b, "Name").eq_ignore_ascii_case(&name))
            })
            .or_else(|| {
                bindings
                    .iter()
                    .find(|b| text(b, "InterfaceDescription").eq_ignore_ascii_case(&description))
            })
            .ok_or_else(|| {
                windows::core::Error::new(
                    windows::Win32::Foundation::E_INVALIDARG,
                    format!("adapter {guid} not found"),
                )
            })?;
        let method = if enabled { "Enable" } else { "Disable" };
        // SAFETY: plain COM call with the path of a live instance.
        unsafe {
            services.ExecMethod(
                &path(binding),
                &BSTR::from(method),
                WBEM_FLAG_RETURN_WBEM_COMPLETE,
                None,
                None,
                None,
                None,
            )
        }
    })
}

pub fn nrpt_rules() -> SysResult<Vec<Rule>> {
    on_thread("nrpt_list", || {
        let services = connect(DNS)?;
        let output = call_static(&services, "PS_DnsClientNrptRule", "Get", &[])?;
        let rules = match output {
            Some(output) => objects(&get(&output, "cmdletOutput")?),
            None => Vec::new(),
        };
        Ok(rules
            .iter()
            .map(|r| Rule {
                name: text(r, "Name"),
                namespaces: strings(r, "Namespace"),
                servers: strings(r, "NameServers"),
                comment: text(r, "Comment"),
            })
            .collect())
    })
}

pub fn add_nrpt(
    namespaces: Vec<String>,
    servers: Vec<String>,
    comment: String,
) -> SysResult<String> {
    on_thread("nrpt_add", move || {
        let services = connect(DNS)?;
        let output = call_static(
            &services,
            "PS_DnsClientNrptRule",
            "Add",
            &[
                ("Namespace", strings_variant(&namespaces)?),
                ("NameServers", strings_variant(&servers)?),
                ("Comment", VARIANT::from(comment.as_str())),
                ("PassThru", VARIANT::from(true)),
            ],
        )?;
        let rule = output
            .map(|o| get(&o, "cmdletOutput"))
            .transpose()?
            .and_then(|v| objects(&v).into_iter().next());
        match rule.map(|r| text(&r, "Name")) {
            Some(name) if !name.is_empty() => Ok(name),
            _ => Err(windows::core::Error::new(
                windows::Win32::Foundation::E_UNEXPECTED,
                "the new rule has no name",
            )),
        }
    })
}

pub fn remove_nrpt(name: String) -> SysResult<()> {
    on_thread("nrpt_remove", move || {
        let services = connect(DNS)?;
        call_static(
            &services,
            "PS_DnsClientNrptRule",
            "Remove",
            &[
                ("Name", VARIANT::from(name.as_str())),
                ("Force", VARIANT::from(true)),
            ],
        )
        .map(|_| ())
    })
}

pub fn doh_entries() -> SysResult<Vec<Doh>> {
    on_thread("doh_list", || {
        let services = connect(STANDARD)?;
        let entries = query(
            &services,
            "SELECT * FROM MSFT_DNSClientDohServerAddress",
            None,
        )?;
        Ok(entries
            .iter()
            .map(|e| Doh {
                address: text(e, "ServerAddress"),
                template: text(e, "DohTemplate"),
                fallback: flag(e, "AllowFallbackToUdp").unwrap_or(true),
            })
            .collect())
    })
}

pub fn add_doh(address: String, template: String, fallback: bool) -> SysResult<()> {
    on_thread("doh_add", move || {
        let services = connect(STANDARD)?;
        // SAFETY: plain COM calls; the out pointer points at an owned Option.
        unsafe {
            let mut class = None;
            services.GetObject(
                &BSTR::from("MSFT_DNSClientDohServerAddress"),
                WBEM_FLAG_RETURN_WBEM_COMPLETE,
                None,
                Some(&mut class),
                None,
            )?;
            let class: IWbemClassObject = class.ok_or_else(|| {
                windows::core::Error::from_hresult(windows::Win32::Foundation::E_POINTER)
            })?;
            let entry = class.SpawnInstance(0)?;
            put(&entry, "ServerAddress", &VARIANT::from(address.as_str()))?;
            put(&entry, "DohTemplate", &VARIANT::from(template.as_str()))?;
            put(&entry, "AllowFallbackToUdp", &VARIANT::from(fallback))?;
            put(&entry, "AutoUpgrade", &VARIANT::from(true))?;
            services.PutInstance(
                &entry,
                WBEM_GENERIC_FLAG_TYPE(WBEM_FLAG_CREATE_ONLY.0),
                None,
                None,
            )
        }
    })
}

pub fn remove_doh(address: String) -> SysResult<()> {
    on_thread("doh_remove", move || {
        let services = connect(STANDARD)?;
        let wql = format!(
            "SELECT * FROM MSFT_DNSClientDohServerAddress WHERE ServerAddress = {}",
            quoted(&address)
        );
        let found = query(&services, &wql, None)?;
        if found.is_empty() {
            return Err(windows::core::Error::new(
                windows::Win32::Foundation::E_INVALIDARG,
                format!("no DNS-over-HTTPS entry for {address}"),
            ));
        }
        for entry in found {
            // SAFETY: plain COM call with the path of a live instance.
            unsafe {
                services.DeleteInstance(
                    &path(&entry),
                    WBEM_FLAG_RETURN_WBEM_COMPLETE,
                    None,
                    None,
                )?;
            }
        }
        Ok(())
    })
}

pub fn flush() -> SysResult<()> {
    on_thread("flush", || {
        let services = connect(STANDARD)?;
        call_static(&services, "MSFT_DNSClientCache", "Clear", &[]).map(|_| ())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wql_literals_are_escaped() {
        assert_eq!(quoted("1.1.1.1"), "'1.1.1.1'");
        assert_eq!(quoted("a'b\\c"), "'a\\'b\\\\c'");
    }

    #[test]
    fn string_arrays_round_trip() {
        let items = vec!["203.0.113.7".to_string(), "2001:db8::1".to_string()];
        let value = strings_variant(&items).unwrap();
        let array = array_of(&value, VT_BSTR).unwrap();
        let read: Vec<String> = bounds(array)
            .map(|index| {
                let mut item = BSTR::new();
                unsafe { SafeArrayGetElement(array, &index, (&raw mut item).cast()) }.unwrap();
                item.display().to_string()
            })
            .collect();
        assert_eq!(read, items);
        assert!(array_of(&strings_variant(&[]).unwrap(), VT_BSTR).is_some());
    }

    #[test]
    fn reads_and_reports_errors() {
        nrpt_rules().unwrap();
        doh_entries().unwrap();
        let error = remove_nrpt("{00000000-0000-0000-0000-000000000000}".into()).unwrap_err();
        assert!(error.to_string().starts_with("nrpt_remove: "), "{error}");
        assert!(remove_doh("203.0.113.254".into()).is_err());
        assert!(set_dns(u32::MAX, Vec::new()).is_err());
        assert!(
            set_ipv6(
                "{00000000-0000-0000-0000-000000000000}".into(),
                "no such adapter".into(),
                "no such adapter".into(),
                true
            )
            .is_err()
        );
    }

    #[test]
    fn one_call_is_quick() {
        nrpt_rules().unwrap();
        let started = std::time::Instant::now();
        for _ in 0..8 {
            nrpt_rules().unwrap();
            doh_entries().unwrap();
        }
        assert!(
            started.elapsed() < Duration::from_secs(4),
            "{:?}",
            started.elapsed()
        );
    }
}
