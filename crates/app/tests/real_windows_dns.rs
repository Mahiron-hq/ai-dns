#![cfg(windows)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::net::{IpAddr, UdpSocket};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use aidns_core::platform::Platform;
use aidns_core::probe::Network;
use aidns_probe::LiveNetwork;
use aidns_system::windows::WindowsPlatform;

const ZONE: &str = ".aidns-test.invalid";
const MARK: &str = "AIDNS-TEST";

static TURN: std::sync::Mutex<()> = std::sync::Mutex::new(());

struct Responder {
    stop: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl Responder {
    fn start(address: &str, answer: [u8; 4]) -> Responder {
        let socket = UdpSocket::bind((address, 53)).expect("port 53 is busy");
        socket
            .set_read_timeout(Some(Duration::from_millis(100)))
            .unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let handle = std::thread::spawn(move || {
            let mut buffer = [0u8; 512];
            while !flag.load(Ordering::Relaxed) {
                let Ok((size, from)) = socket.recv_from(&mut buffer) else {
                    continue;
                };
                if let Some(reply) = reply(&buffer[..size], answer) {
                    let _ = socket.send_to(&reply, from);
                }
            }
        });
        Responder {
            stop,
            handle: Some(handle),
        }
    }
}

impl Drop for Responder {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn reply(query: &[u8], answer: [u8; 4]) -> Option<Vec<u8>> {
    if query.len() < 17 {
        return None;
    }
    let mut end = 12;
    while *query.get(end)? != 0 {
        end += usize::from(query[end]) + 1;
    }
    let question_end = end + 5;
    let kind = u16::from_be_bytes([*query.get(end + 1)?, *query.get(end + 2)?]);
    let mut out = query.get(..question_end)?.to_vec();
    out[2] = 0x81;
    out[3] = 0x80;
    out[6] = 0;
    out[7] = u8::from(kind == 1);
    out[8..12].fill(0);
    if kind == 1 {
        out.extend_from_slice(&[0xC0, 0x0C, 0, 1, 0, 1, 0, 0, 0, 5, 0, 4]);
        out.extend_from_slice(&answer);
    }
    Some(out)
}

struct Rule<'a> {
    platform: &'a WindowsPlatform,
    id: String,
}

impl<'a> Rule<'a> {
    fn add(platform: &'a WindowsPlatform, servers: &[IpAddr]) -> Rule<'a> {
        let id = platform
            .add_nrpt(&[ZONE.into()], servers, MARK)
            .expect("the rule was not added");
        Rule { platform, id }
    }
}

impl Drop for Rule<'_> {
    fn drop(&mut self) {
        let _ = self.platform.remove_nrpt(&self.id);
    }
}

fn lookups(
    network: &LiveNetwork,
    platform: &WindowsPlatform,
    round: &str,
    count: usize,
) -> Vec<Option<IpAddr>> {
    platform.flush_dns().unwrap();
    let names: Vec<String> = (0..count).map(|i| format!("{round}{i}{ZONE}")).collect();
    network
        .system_resolve(&names)
        .into_iter()
        .map(|r| r.ok().and_then(|a| a.first().copied()))
        .collect()
}

#[test]
#[ignore = "adds a name rule and answers on 127.0.0.1:53; needs administrator rights"]
fn windows_asks_the_rule_servers_and_forgets_them_after_removal() {
    let _turn = TURN
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let platform = WindowsPlatform::new();
    let network = LiveNetwork::system().unwrap();
    let proxy = Responder::start("127.0.0.1", [203, 0, 113, 9]);
    let wanted: IpAddr = "203.0.113.9".parse().unwrap();

    let before = lookups(&network, &platform, "a", 6);
    assert!(before.iter().all(Option::is_none), "{before:?}");

    let rule = Rule::add(&platform, &["127.0.0.1".parse().unwrap()]);
    std::thread::sleep(Duration::from_secs(3));
    let during = lookups(&network, &platform, "b", 12);
    assert!(
        during.iter().all(|a| *a == Some(wanted)),
        "the rule server was not used: {during:?}"
    );
    assert!(
        platform
            .nrpt_rules()
            .unwrap()
            .iter()
            .any(|r| r.id == rule.id && r.comment == MARK)
    );

    let id = rule.id.clone();
    drop(rule);
    let after = lookups(&network, &platform, "c", 6);
    assert!(after.iter().all(Option::is_none), "{after:?}");
    assert!(!platform.nrpt_rules().unwrap().iter().any(|r| r.id == id));
    drop(proxy);
}

#[test]
#[ignore = "adds a name rule and answers on 127.0.0.1:53 and 127.0.0.2:53; needs administrator rights"]
fn a_second_server_in_a_rule_can_answer_instead_of_the_first() {
    let _turn = TURN
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let platform = WindowsPlatform::new();
    let network = LiveNetwork::system().unwrap();
    let first = Responder::start("127.0.0.1", [203, 0, 113, 9]);
    let second = Responder::start("127.0.0.2", [203, 0, 113, 10]);
    let rule = Rule::add(
        &platform,
        &["127.0.0.1".parse().unwrap(), "127.0.0.2".parse().unwrap()],
    );
    let answers = lookups(&network, &platform, "d", 30);
    drop(rule);
    drop(first);
    drop(second);
    let from_first = answers
        .iter()
        .filter(|a| **a == Some("203.0.113.9".parse().unwrap()))
        .count();
    let from_second = answers
        .iter()
        .filter(|a| **a == Some("203.0.113.10".parse().unwrap()))
        .count();
    assert_eq!(from_first + from_second, answers.len(), "{answers:?}");
    println!("first server: {from_first}, second server: {from_second}");
}
