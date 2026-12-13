// SPDX-License-Identifier: GPL-3.0-or-later
//! The `network` collector, restricted to `interfaces`, `default_ipv4`, `default_ipv6`,
//! `all_ipv4_addresses` and `all_ipv6_addresses`, from the same commands `LinuxNetwork` runs:
//! `ip -4 route get`, `ip -6 route get` and `ip addr show primary|secondary`, whose lines are
//! parsed as it parses them for every directory of `/sys/class/net`. It runs those two once per
//! directory (`dev <name>`); once for all of them prints the same lines. The per-interface dicts,
//! `locally_reachable_ips` and the `ethtool` features are left out: those keys are absent.
//!
//! Without an `ip` command the reference writes no network fact, and neither does the native.
//! When one of the reference's reads raises, its fact collector drops every network fact and the
//! module goes on; the native does the same.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;

use serde_json::{Map, Value};

use crate::natives::runtime::{self, Clock, Root, Stop, bin_path, py_split, run};

mod state;

#[cfg(test)]
use state::two;
use state::{State, insert};

/// The addresses the reference asks the kernel to route.
const PROBE_V4: &str = "8.8.8.8";
const PROBE_V6: &str = "2404:6800:400a:800::1012";

/// The facts, none where the reference writes none, or why to stop: `ip` found and not
/// startable fails the reference's module (hand back), and the task's deadline and cancel bound
/// every command.
pub fn collect(
    root: &Root,
    env: &BTreeMap<String, String>,
    clock: Clock,
) -> Result<Map<String, Value>, Stop> {
    let Some(ip) = bin_path(root, env, "ip") else {
        return Ok(Map::new());
    };
    let commands: [&[&str]; 4] = [
        &["-4", "route", "get", PROBE_V4],
        &["-6", "route", "get", PROBE_V6],
        &["addr", "show", "primary"],
        &["addr", "show", "secondary"],
    ];
    let mut ran = run_together(env, clock, &ip, &commands)?.into_iter();
    let started = || Stop::from("ip was found and could not be started");
    let mut next = || ran.next().flatten().ok_or_else(started);
    let mut state = State {
        names: Vec::new(),
        default_ipv4: default_route(&next()?.1, PROBE_V4),
        default_ipv6: default_route(&next()?.1, PROBE_V6),
        all_ipv4: Vec::new(),
        all_ipv6: Vec::new(),
        macaddress: None,
    };
    let mut primary = next()?;
    if primary.0 != 0 {
        // busybox `ip` knows no `primary`.
        primary = run(env, clock, &ip, &["addr", "show"])?.ok_or_else(started)?;
    }
    let secondary = next()?;
    let outputs = [printed(&primary), printed(&secondary)];
    for name in &device_names(root) {
        let Some(device) = state.device(root, name) else {
            return Ok(Map::new());
        };
        for blocks in &outputs {
            if state.parse(&device, lines_of(blocks, name)).is_none() {
                return Ok(Map::new());
            }
        }
    }
    let mut interfaces: Vec<String> = Vec::new();
    for name in &state.names {
        insert(&mut interfaces, &name.replace(':', "_"));
    }
    let mut facts = Map::new();
    facts.insert("interfaces".into(), interfaces.into());
    facts.insert("default_ipv4".into(), Value::Object(state.default_ipv4));
    facts.insert("default_ipv6".into(), Value::Object(state.default_ipv6));
    facts.insert("all_ipv4_addresses".into(), state.all_ipv4.into());
    facts.insert("all_ipv6_addresses".into(), state.all_ipv6.into());
    Ok(facts)
}

/// Every command at once, each on its own thread: they only read the kernel's tables. Each is
/// bounded by the task's deadline; the task's cancel, which only this thread may ask, is polled
/// while they run (`wait_polling_cancel`) and stops them all. Each exit code and output, `None` for one that could not
/// be started.
fn run_together(
    env: &BTreeMap<String, String>,
    clock: Clock,
    program: &Path,
    commands: &[&[&str]],
) -> Result<Vec<Option<(i32, String)>>, Stop> {
    let halt = AtomicBool::new(false);
    let halted = || halt.load(Ordering::Relaxed);
    let deadline = clock.deadline;
    let (sender, receiver) = mpsc::channel();
    let mut results: Vec<Option<(i32, String)>> = vec![None; commands.len()];
    let mut stop = None;
    std::thread::scope(|scope| {
        for (at, args) in commands.iter().enumerate() {
            let sender = sender.clone();
            scope.spawn(move || {
                let clock = Clock {
                    deadline,
                    cancelled: &halted,
                };
                let _ = sender.send((at, run(env, clock, program, args)));
            });
        }
        drop(sender);
        loop {
            match runtime::wait_polling_cancel(&receiver, clock, &halt) {
                Ok(Some((at, Ok(ran)))) => results[at] = ran,
                Ok(Some((_, Err(error)))) => {
                    stop.get_or_insert(error);
                    halt.store(true, Ordering::Relaxed);
                }
                Ok(None) => break,
                Err(cancelled) => {
                    // The halted commands end on their own; the scope waits for them.
                    stop.get_or_insert(cancelled);
                    break;
                }
            }
        }
    });
    match stop {
        Some(stop) => Err(stop),
        None => Ok(results),
    }
}

/// The blocks of what `ip` printed, none when it failed.
fn printed((code, out): &(i32, String)) -> Vec<(&str, String)> {
    by_device(if *code == 0 { out } else { "" })
}

/// What `ip addr show` prints under each device's header line, `2: eth0@if3: <...>`, by the name
/// the header gives.
fn by_device(out: &str) -> Vec<(&str, String)> {
    let mut blocks: Vec<(&str, String)> = Vec::new();
    for line in runtime::splitlines(out) {
        if line.starts_with(char::is_whitespace) {
            if let Some((_, lines)) = blocks.last_mut() {
                lines.push_str(line);
                lines.push('\n');
            }
        } else if let Some(name) = line.split(": ").nth(1) {
            blocks.push((name, String::new()));
        }
    }
    blocks
}

/// The lines of the device `name`, whose header may add `@` and its peer.
fn lines_of<'a>(blocks: &'a [(&str, String)], name: &str) -> &'a str {
    blocks
        .iter()
        .find(|(header, _)| {
            *header == name || header.rsplit_once('@').is_some_and(|(own, _)| own == name)
        })
        .map_or("", |(_, lines)| lines)
}

/// `glob('/sys/class/net/*')` keeping directories: directory order, no hidden name.
fn device_names(root: &Root) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(root.path("/sys/class/net")) else {
        return Vec::new();
    };
    entries
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| !name.starts_with('.'))
        .filter(|name| root.path(&format!("/sys/class/net/{name}")).is_dir())
        .collect()
}

/// `get_default_interfaces` for one family: the words after `dev`, `src` and `via` on the first
/// line, when that line starts with the address asked about.
fn default_route(out: &str, probe: &str) -> Map<String, Value> {
    let mut found = Map::new();
    let words: Vec<&str> = runtime::splitlines(out)
        .first()
        .map(|line| py_split(line).collect())
        .unwrap_or_default();
    if words.first() != Some(&probe) {
        return found;
    }
    for pair in words.windows(2) {
        let key = match pair[0] {
            "dev" => "interface",
            "src" => "address",
            "via" if pair[1] != probe => "gateway",
            _ => continue,
        };
        found.insert(key.into(), pair[1].into());
    }
    found
}

#[cfg(test)]
pub mod tests {
    #[cfg(target_os = "linux")]
    use std::os::unix::fs::PermissionsExt;

    #[cfg(target_os = "linux")]
    use serde_json::json;

    use super::super::tests::FakeRoot;
    use super::*;
    use crate::natives::runtime::unbounded;

    /// An `ip` at `/usr/sbin/ip` answering the reference's commands with what a guest with one
    /// ethernet interface, a secondary address and IPv6 printed (addresses from the
    /// documentation ranges).
    #[cfg(target_os = "linux")]
    pub const IP: &str = r#"#!/bin/sh
case "$*" in
"-4 route get 8.8.8.8")
  echo "8.8.8.8 via 192.0.2.1 dev eth0 src 192.0.2.10 uid 1000"
  echo "    cache" ;;
"-6 route get 2404:6800:400a:800::1012")
  echo "2404:6800:400a:800::1012 from :: via fe80::1 dev eth0 proto ra src 2001:db8::10 metric 100 pref medium" ;;
"addr show primary")
  cat <<'EOF'
1: lo: <LOOPBACK,UP,LOWER_UP> mtu 65536 qdisc noqueue state UNKNOWN group default qlen 1000
    link/loopback 00:00:00:00:00:00 brd 00:00:00:00:00:00
    inet 127.0.0.1/8 scope host lo
       valid_lft forever preferred_lft forever
    inet6 ::1/128 scope host noprefixroute
       valid_lft forever preferred_lft forever
2: eth0@if7: <BROADCAST,MULTICAST,UP,LOWER_UP> mtu 1500 qdisc fq_codel state UP group default qlen 1000
    link/ether 52:54:00:12:34:56 brd ff:ff:ff:ff:ff:ff
    altname enp6s18
    inet 192.0.2.10/24 metric 100 brd 192.0.2.255 scope global dynamic eth0
       valid_lft 86000sec preferred_lft 86000sec
    inet6 2001:db8::10/64 scope global dynamic mngtmpaddr noprefixroute
       valid_lft 86000sec preferred_lft 14000sec
    inet6 fe80::5054:ff:fe12:3456/64 scope link
       valid_lft forever preferred_lft forever
EOF
  ;;
"addr show secondary")
  cat <<'EOF'
2: eth0@if7: <BROADCAST,MULTICAST,UP,LOWER_UP> mtu 1500 qdisc fq_codel state UP group default qlen 1000
    inet 192.0.2.11/24 brd 192.0.2.255 scope global secondary eth0:1
       valid_lft forever preferred_lft forever
EOF
  ;;
*) exit 1 ;;
esac
"#;

    /// `/sys/class/net` for that guest: `lo` and `eth0`.
    pub fn sysfs(fake: &FakeRoot) {
        for (name, address, mtu, kind) in [
            ("lo", "00:00:00:00:00:00", "65536", "772"),
            ("eth0", "52:54:00:12:34:56", "1500", "1"),
        ] {
            let dir = format!("/sys/class/net/{name}");
            fake.write(&format!("{dir}/address"), &format!("{address}\n"))
                .write(&format!("{dir}/mtu"), &format!("{mtu}\n"))
                .write(&format!("{dir}/type"), &format!("{kind}\n"))
                .write(&format!("{dir}/flags"), "0x1003\n")
                .write(&format!("{dir}/operstate"), "up\n");
        }
    }

    #[cfg(target_os = "linux")]
    pub fn install_ip(fake: &FakeRoot, script: &str) {
        fake.write("/usr/sbin/ip", script);
        std::fs::set_permissions(
            fake.0.join("usr/sbin/ip"),
            std::fs::Permissions::from_mode(0o755),
        )
        .unwrap();
    }

    fn env() -> BTreeMap<String, String> {
        BTreeMap::from([("PATH".to_string(), "/usr/bin".to_string())])
    }

    /// Routes, broadcast, a missing route, dropped reads, a hung `ip` and busybox follow the reference.
    #[test]
    #[cfg(target_os = "linux")]
    #[expect(clippy::too_many_lines)]
    fn the_network_facts_follow_the_reference_on_linux() {
        {
            let fake = FakeRoot::new("network");
            sysfs(&fake);
            install_ip(&fake, IP);
            let facts = collect(&fake.root(), &env(), unbounded()).unwrap();
            let mut names = facts["interfaces"]
                .as_array()
                .unwrap()
                .iter()
                .map(|name| name.as_str().unwrap().to_string())
                .collect::<Vec<_>>();
            names.sort();
            assert_eq!(names, ["eth0", "eth0_1", "lo"]);
            assert_eq!(
                facts["default_ipv4"],
                json!({
                    "gateway": "192.0.2.1",
                    "interface": "eth0",
                    "address": "192.0.2.10",
                    "broadcast": "",
                    "netmask": "255.255.255.0",
                    "network": "192.0.2.0",
                    "prefix": "24",
                    "macaddress": "52:54:00:12:34:56",
                    "mtu": 1500,
                    "type": "ether",
                    "alias": "eth0",
                })
            );
            assert_eq!(
                facts["default_ipv6"],
                json!({
                    "gateway": "fe80::1",
                    "interface": "eth0",
                    "address": "2001:db8::10",
                    "prefix": "64",
                    "scope": "global",
                    "macaddress": "52:54:00:12:34:56",
                    "mtu": 1500,
                    "type": "ether",
                })
            );
            assert_eq!(
                facts["all_ipv4_addresses"],
                json!(["192.0.2.10", "192.0.2.11"])
            );
            assert_eq!(
                facts["all_ipv6_addresses"],
                json!(["2001:db8::10", "fe80::5054:ff:fe12:3456"])
            );
        }
        {
            let fake = FakeRoot::new("network-brd");
            sysfs(&fake);
            install_ip(&fake, &IP.replace(" metric 100 brd", " brd"));
            let facts = collect(&fake.root(), &env(), unbounded()).unwrap();
            assert_eq!(facts["default_ipv4"]["broadcast"], "192.0.2.255");
        }
        {
            let fake = FakeRoot::new("network-no-route");
            sysfs(&fake);
            let script = IP
            .replace(
                r#"echo "2404:6800:400a:800::1012 from :: via fe80::1 dev eth0 proto ra src 2001:db8::10 metric 100 pref medium""#,
                "echo 'RTNETLINK answers: Network is unreachable' >&2; exit 2",
            )
            .replace(" src 192.0.2.10 uid 1000", " uid 1000");
            install_ip(&fake, &script);
            let facts = collect(&fake.root(), &env(), unbounded()).unwrap();
            assert_eq!(facts["default_ipv6"], json!({}));
            assert_eq!(
                facts["default_ipv4"],
                json!({"gateway": "192.0.2.1", "interface": "eth0"})
            );
        }
        {
            let fake = FakeRoot::new("network-raise");
            sysfs(&fake);
            install_ip(&fake, IP);
            // On `lo`, which carries no default address: the read alone raises.
            fake.write("/sys/class/net/lo/mtu", "jumbo\n");
            assert_eq!(
                collect(&fake.root(), &env(), unbounded()).unwrap(),
                Map::new()
            );

            let fake = FakeRoot::new("network-no-mac");
            sysfs(&fake);
            install_ip(&fake, IP);
            std::fs::remove_file(fake.0.join("sys/class/net/eth0/address")).unwrap();
            std::fs::remove_file(fake.0.join("sys/class/net/lo/address")).unwrap();
            assert_eq!(
                collect(&fake.root(), &env(), unbounded()).unwrap(),
                Map::new()
            );

            let fake = FakeRoot::new("network-no-exec");
            sysfs(&fake);
            install_ip(&fake, "#!/nonexistent/sh\n");
            assert!(collect(&fake.root(), &env(), unbounded()).is_err());
        }
        {
            let fake = FakeRoot::new("network-hung");
            sysfs(&fake);
            install_ip(&fake, "#!/bin/sh\nsleep 30\n");
            let started = std::time::Instant::now();
            let clock = Clock {
                deadline: Some(started + std::time::Duration::from_secs(1)),
                cancelled: &|| false,
            };
            let stop = collect(&fake.root(), &env(), clock).unwrap_err();
            assert!(matches!(stop, Stop::TimedOut), "{stop:?}");
            assert!(started.elapsed().as_secs() < 10, "{:?}", started.elapsed());

            let asked = std::cell::Cell::new(0);
            let cancelled = || {
                asked.set(asked.get() + 1);
                asked.get() > 5
            };
            let started = std::time::Instant::now();
            let clock = Clock {
                deadline: None,
                cancelled: &cancelled,
            };
            let stop = collect(&fake.root(), &env(), clock).unwrap_err();
            assert!(matches!(stop, Stop::Cancelled), "{stop:?}");
            assert!(started.elapsed().as_secs() < 10, "{:?}", started.elapsed());
        }
        {
            let fake = FakeRoot::new("network-busybox");
            sysfs(&fake);
            let script = IP.replace("\"addr show primary\")", "\"addr show\")");
            install_ip(&fake, &script);
            let facts = collect(&fake.root(), &env(), unbounded()).unwrap();
            assert_eq!(facts["default_ipv4"]["mtu"], 1500);
        }
    }

    /// Four commands, however many interfaces the host has.
    #[test]
    #[cfg(target_os = "linux")]
    fn ip_runs_four_times_whatever_the_interfaces() {
        let fake = FakeRoot::new("network-runs");
        sysfs(&fake);
        for extra in ["eth1", "eth2", "eth3"] {
            fake.write(&format!("/sys/class/net/{extra}/mtu"), "1500\n");
        }
        let log = fake.0.join("runs");
        let counting = format!("#!/bin/sh\necho \"$*\" >> '{}'\n", log.display());
        install_ip(&fake, &IP.replacen("#!/bin/sh\n", &counting, 1));
        collect(&fake.root(), &env(), unbounded()).unwrap();
        assert_eq!(std::fs::read_to_string(log).unwrap().lines().count(), 4);
    }

    /// Without `ip` there is no network fact; device types and the slash split follow the reference.
    #[test]
    fn the_network_helpers_follow_the_reference() {
        {
            let fake = FakeRoot::new("network-no-ip");
            sysfs(&fake);
            fake.mkdir("/sbin").mkdir("/usr/sbin");
            assert_eq!(
                collect(&fake.root(), &env(), unbounded()).unwrap(),
                Map::new()
            );
        }
        {
            let fake = FakeRoot::new("network-types");
            fake.write("/sys/class/net/br0/type", "1\n")
                .mkdir("/sys/class/net/br0/bridge")
                .write("/sys/class/net/wg0/type", "65534\n")
                .write("/sys/class/net/x0/type", "7\n")
                .mkdir("/sys/class/net/none");
            let mut state = State {
                names: Vec::new(),
                default_ipv4: Map::new(),
                default_ipv6: Map::new(),
                all_ipv4: Vec::new(),
                all_ipv6: Vec::new(),
                macaddress: None,
            };
            let kind = |state: &mut State, name| state.device(&fake.root(), name).unwrap().kind;
            assert_eq!(kind(&mut state, "br0").as_deref(), Some("bridge"));
            assert_eq!(kind(&mut state, "wg0").as_deref(), Some("tunnel"));
            assert_eq!(kind(&mut state, "x0").as_deref(), Some("unknown"));
            assert_eq!(kind(&mut state, "none"), None);
            fake.mkdir("/sys/class/net/bond0/bonding");
            assert!(state.device(&fake.root(), "bond0").is_none(), "no mode");
        }
        {
            assert_eq!(two("10.0.0.1/8"), Some(("10.0.0.1", "8")));
            assert_eq!(two("10.0.0.1"), None);
            assert_eq!(two("a/b/c"), None);
        }
    }
}
