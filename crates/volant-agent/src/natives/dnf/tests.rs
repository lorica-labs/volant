// SPDX-License-Identifier: GPL-3.0-or-later
//! The dnf tests, on a fake root with a stub `rpm`.

use std::collections::BTreeMap;
use std::fs::File;
use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{Map, Value, json};

use super::answer;
use super::repos::{Expiry, parse_expiry};
use crate::natives::runtime::{Stop, unbounded};
use crate::natives::setup::tests::FakeRoot;

const NOW: u64 = 1_800_000_000;
const REPO: &str = "/etc/yum.repos.d/base.repo";
const CACHED: &str = "/var/cache/dnf/baseos-0123456789abcdef";
const PRIMARY: &str = "/var/cache/dnf/baseos-0123456789abcdef/repodata/ab12-primary.xml.gz";
const RPM: &str = "/bin/rpm";
/// `rpm -q` as it answers on a host that has `bash`, `coreutils` and `python3.11`.
const STUB_RPM: &str = r#"rc=0
for a in "$@"; do
  case "$a" in
    bash|coreutils|python3.11) echo "$a" ;;
    bash-5.1) echo bash ;;
    -q|--qf|--|'%{NAME}\n') ;;
    *) echo "package $a is not installed"; rc=$((rc + 1)) ;;
  esac
done
exit $rc"#;

/// A converged host: root's dnf bindings, one enabled repository whose metadata is a day old
/// and newer than its `.repo` file, no lock, and the stub `rpm` on `PATH`.
struct Host {
    fake: FakeRoot,
}

impl Host {
    fn new(name: &str) -> Host {
        let fake = FakeRoot::new(&format!("dnf-{name}"));
        fake.write("/usr/lib/python3.9/site-packages/dnf/__init__.py", "")
            .write("/etc/dnf/dnf.conf", "[main]\ngpgcheck=1\n# a comment\n")
            .write(PRIMARY, "")
            .script(RPM, STUB_RPM);
        let host = Host { fake };
        host.write(REPO, "[baseos]\nname=Base\nenabled=1\n");
        host.age(PRIMARY, 86_400);
        host
    }

    fn path(&self, path: &str) -> PathBuf {
        self.fake.0.join(path.trim_start_matches('/'))
    }

    /// A configuration file is written as an old one, so that a row that rewrites it does not
    /// also make it newer than the metadata.
    fn write(&self, path: &str, content: &str) {
        self.fake.write(path, content);
        if path.starts_with("/etc/") {
            self.age(path, 1_000_000);
        }
    }

    /// The file was last modified `seconds` before `NOW` (a negative number: after).
    fn age(&self, path: &str, seconds: i64) {
        let file = File::options().write(true).open(self.path(path)).unwrap();
        let when = UNIX_EPOCH + Duration::from_secs(NOW.checked_add_signed(-seconds).unwrap());
        file.set_modified(when).unwrap();
    }

    fn run(&self, args: &Value, uid: u32) -> Result<Map<String, Value>, Stop> {
        let env = BTreeMap::from([("PATH".to_string(), "/bin".to_string())]);
        answer(
            args.as_object().unwrap(),
            &self.fake.root(),
            &env,
            uid,
            SystemTime::UNIX_EPOCH + Duration::from_secs(NOW),
            unbounded(),
        )
    }

    fn reason(&self, args: &Value, uid: u32) -> Option<String> {
        match self.run(args, uid) {
            Err(Stop::HandBack(reason)) => Some(reason),
            _ => None,
        }
    }
}

/// The reason guard's cases (`natives::tests`): values read from the host's files and from
/// `rpm`, which the reasons must not repeat.
pub(in crate::natives) fn secret_probes() -> Vec<crate::natives::tests::Probe> {
    let probe = |case: &'static str, secret: &'static str, tweak: &dyn Fn(&Host)| {
        let host = Host::new("secret");
        tweak(&host);
        (case, secret, host.reason(&json!({"name": "bash"}), 0))
    };
    vec![
        probe("dnf enabled", "k3s0secret0t", &|host| {
            host.write(REPO, "[baseos]\nenabled=k3s0secret0t\n");
        }),
        probe("dnf metadata_expire", "k3s0secret0u", &|host| {
            host.write(REPO, "[baseos]\nmetadata_expire=k3s0secret0u\n");
        }),
        probe("dnf configuration line", "k3s0secret0v", &|host| {
            host.write("/etc/dnf/dnf.conf", "[main]\nk3s0secret0v\n");
        }),
        probe("dnf repository id", "k3s0secret0w", &|host| {
            host.write(REPO, "[k3s0secret0w!]\n");
        }),
        probe("dnf rpm output", "k3s0secret0x", &|host| {
            host.fake.command(RPM, "k3s0secret0x", 0);
        }),
    ]
}

/// What the module answers when every package is installed and nothing needs fetching.
#[rstest::rstest]
#[case::single(json!({"name": "bash"}), |_: &Host| {})]
#[case::list(json!({"name": ["bash", "coreutils"]}), |_: &Host| {})]
#[case::comma_string(json!({"name": "bash,coreutils"}), |_: &Host| {})]
#[case::pkg_alias(json!({"pkg": "bash"}), |_: &Host| {})]
#[case::state_installed(json!({"name": "bash", "state": "installed"}), |_: &Host| {})]
#[case::state_present(json!({"name": "bash", "state": "present"}), |_: &Host| {})]
#[case::state_null(json!({"name": "bash", "state": null}), |_: &Host| {})]
#[case::dotted_name(json!({"name": "python3.11"}), |_: &Host| {})]
#[case::several_versions(json!({"name": "bash"}), |host: &Host| {
    host.fake.script(RPM, "echo bash\necho bash");
})]
#[case::disabled_repository_without_cache(json!({"name": "bash"}), |host: &Host| {
    host.write(REPO, "[baseos]\nenabled = no\n");
    std::fs::remove_dir_all(host.path(CACHED)).unwrap();
})]
#[case::no_repository(json!({"name": "bash"}), |host: &Host| {
    std::fs::remove_file(host.path(REPO)).unwrap();
})]
#[case::metadata_never_expires(json!({"name": "bash"}), |host: &Host| {
    host.write(REPO, "[baseos]\nmetadata_expire=never\n");
    host.age(REPO, 100_000_000);
    host.age(PRIMARY, 50_000_000);
})]
#[case::metadata_from_the_future(json!({"name": "bash"}), |host: &Host| {
    host.age(PRIMARY, -5_000);
})]
#[case::metadata_just_inside_the_margin(json!({"name": "bash"}), |host: &Host| {
    host.age(PRIMARY, 172_800 - 300);
})]
#[case::empty_excludepkgs(json!({"name": "bash"}), |host: &Host| {
    host.write("/etc/dnf/dnf.conf", "[main]\nexcludepkgs=\n");
})]
#[case::cache_of_a_longer_id_beside_it(json!({"name": "bash"}), |host: &Host| {
    host.write("/var/cache/dnf/baseos-extra-0123456789abcdef/repodata/x-primary.xml", "");
    host.write("/var/cache/dnf/baseos-0123456789ABCDEF/repodata/x-primary.xml", "");
    host.write("/var/cache/dnf/baseos-0123456789abcde/repodata/x-primary.xml", "");
})]
#[case::continuation_and_spacing(json!({"name": "bash"}), |host: &Host| {
    host.write(REPO, "[baseos]\nname = Base\n  OS\n; note\nenabled=TRUE\nmetadata_expire = 7d\n");
})]
fn a_converged_host_is_answered_like_the_reference(#[case] args: Value, #[case] tweak: fn(&Host)) {
    let host = Host::new("answers");
    tweak(&host);
    let result = host.run(&args, 0).expect("handed back");
    let expected = json!({"msg": "Nothing to do", "changed": false, "results": [], "rc": 0});
    assert_eq!(Value::Object(result.clone()), expected);
    assert_eq!(
        result.keys().collect::<Vec<_>>(),
        ["msg", "changed", "results", "rc"]
    );
}

/// Each row breaks one condition and the native hands the task back, saying which.
#[rstest::rstest]
#[case::extra_argument(json!({"name": "bash", "update_cache": true}), 0, |_: &Host| {}, "update_cache")]
#[case::state_latest(json!({"name": "bash", "state": "latest"}), 0, |_: &Host| {}, "state present or installed")]
#[case::state_absent(json!({"name": "bash", "state": "absent"}), 0, |_: &Host| {}, "state present or installed")]
#[case::name_and_pkg(json!({"name": "bash", "pkg": "bash"}), 0, |_: &Host| {}, "both name and pkg")]
#[case::no_name(json!({}), 0, |_: &Host| {}, "no name")]
#[case::empty_list(json!({"name": []}), 0, |_: &Host| {}, "name is empty")]
#[case::number_in_list(json!({"name": [1]}), 0, |_: &Host| {}, "not a string")]
#[case::glob(json!({"name": "bas*"}), 0, |_: &Host| {}, "exact package name")]
#[case::group(json!({"name": "@core"}), 0, |_: &Host| {}, "exact package name")]
#[case::arch(json!({"name": "bash.x86_64"}), 0, |_: &Host| {}, "exact package name")]
#[case::version(json!({"name": "bash-5.1"}), 0, |_: &Host| {}, "other than the ones asked")]
#[case::space(json!({"name": "bash, coreutils"}), 0, |_: &Host| {}, "exact package name")]
#[case::not_root(json!({"name": "bash"}), 1000, |_: &Host| {}, "does not run as root")]
#[case::lock(json!({"name": "bash"}), 0, |host: &Host| {
    host.write("/var/cache/dnf/metadata_lock.pid", "1");
}, "lock file")]
#[case::no_bindings(json!({"name": "bash"}), 0, |host: &Host| {
    std::fs::remove_file(host.path("/usr/lib/python3.9/site-packages/dnf/__init__.py")).unwrap();
}, "bindings")]
#[case::excludepkgs(json!({"name": "bash"}), 0, |host: &Host| {
    host.write("/etc/dnf/dnf.conf", "[main]\nexcludepkgs=kernel*\n");
}, "excludepkgs")]
#[case::exclude(json!({"name": "bash"}), 0, |host: &Host| {
    host.write("/etc/dnf/dnf.conf", "[main]\nexclude=kernel*\n");
}, "exclude")]
#[case::includepkgs(json!({"name": "bash"}), 0, |host: &Host| {
    host.write("/etc/dnf/dnf.conf", "[main]\nincludepkgs=bash\n");
}, "includepkgs")]
#[case::cachedir(json!({"name": "bash"}), 0, |host: &Host| {
    host.write("/etc/dnf/dnf.conf", "[main]\ncachedir=/tmp/x\n");
}, "cachedir")]
#[case::reposdir(json!({"name": "bash"}), 0, |host: &Host| {
    host.write("/etc/dnf/dnf.conf", "[main]\nreposdir=/tmp/x\n");
}, "reposdir")]
#[case::installroot(json!({"name": "bash"}), 0, |host: &Host| {
    host.write("/etc/dnf/dnf.conf", "[main]\ninstallroot=/tmp/x\n");
}, "installroot")]
#[case::cacheonly(json!({"name": "bash"}), 0, |host: &Host| {
    host.write("/etc/dnf/dnf.conf", "[main]\ncacheonly=1\n");
}, "cacheonly")]
#[case::repository_in_dnf_conf(json!({"name": "bash"}), 0, |host: &Host| {
    host.write("/etc/dnf/dnf.conf", "[main]\n[extra]\nbaseurl=x\n");
}, "section other than main")]
#[case::odd_line(json!({"name": "bash"}), 0, |host: &Host| {
    host.write(REPO, "[baseos]\nthis is not a setting\n");
}, "has a line")]
#[case::odd_indented_comment(json!({"name": "bash"}), 0, |host: &Host| {
    host.write(REPO, "[baseos]\nenabled=1\n  # note\n");
}, "has a line")]
#[case::not_utf8(json!({"name": "bash"}), 0, |host: &Host| {
    std::fs::write(host.path(REPO), b"[baseos]\nname=\xff\n").unwrap();
}, "not UTF-8")]
#[case::duplicate_id(json!({"name": "bash"}), 0, |host: &Host| {
    host.write("/etc/yum.repos.d/more.repo", "[baseos]\nenabled=0\n");
}, "written twice")]
#[case::main_in_repo_file(json!({"name": "bash"}), 0, |host: &Host| {
    host.write("/etc/yum.repos.d/more.repo", "[main]\n");
}, "plain repository id")]
#[case::bad_enabled(json!({"name": "bash"}), 0, |host: &Host| {
    host.write(REPO, "[baseos]\nenabled=maybe\n");
}, "enabled")]
#[case::bad_metadata_expire(json!({"name": "bash"}), 0, |host: &Host| {
    host.write(REPO, "[baseos]\nmetadata_expire=$expire\n");
}, "metadata_expire")]
#[case::enabled_in_another_case(json!({"name": "bash"}), 0, |host: &Host| {
    host.write(REPO, "[baseos]\nEnabled=0\n");
}, "another case")]
#[case::expired_metadata(json!({"name": "bash"}), 0, |host: &Host| {
    host.age(PRIMARY, 172_800 - 299);
}, "not fresh")]
#[case::repo_newer_than_metadata(json!({"name": "bash"}), 0, |host: &Host| {
    host.age(REPO, 86_000);
}, "newer than the metadata")]
#[case::no_cache_directory(json!({"name": "bash"}), 0, |host: &Host| {
    std::fs::remove_dir_all(host.path(CACHED)).unwrap();
}, "no cache directory")]
#[case::only_the_cache_of_a_longer_id(json!({"name": "bash"}), 0, |host: &Host| {
    std::fs::rename(
        host.path(CACHED),
        host.path("/var/cache/dnf/baseos-extra-0123456789abcdef"),
    )
    .unwrap();
}, "no cache directory")]
#[case::two_cache_directories(json!({"name": "bash"}), 0, |host: &Host| {
    host.write("/var/cache/dnf/baseos-fedcba9876543210/repodata/x-primary.xml", "");
}, "several cache directories")]
#[case::no_primary(json!({"name": "bash"}), 0, |host: &Host| {
    std::fs::remove_file(host.path(PRIMARY)).unwrap();
}, "no primary.xml")]
#[case::no_rpm(json!({"name": "bash"}), 0, |host: &Host| {
    std::fs::remove_file(host.path(RPM)).unwrap();
}, "rpm is not on")]
#[case::rpm_exit_one(json!({"name": "bash"}), 0, |host: &Host| {
    host.fake.command(RPM, "package bash is not installed", 1);
}, "exited with status 1")]
#[case::package_missing(json!({"name": ["bash", "nothere"]}), 0, |_: &Host| {}, "exited with status 1")]
#[case::rpm_prints_another_name(json!({"name": "bash"}), 0, |host: &Host| {
    host.fake.command(RPM, "other", 0);
}, "other than the ones asked")]
fn everything_else_goes_back_to_the_module(
    #[case] args: Value,
    #[case] uid: u32,
    #[case] tweak: fn(&Host),
    #[case] why: &str,
) {
    let host = Host::new("outside");
    tweak(&host);
    let reason = host.reason(&args, uid).expect("answered");
    assert!(reason.contains(why), "{reason}");
}

#[rstest::rstest]
#[case("never", Some(Expiry::Never))]
#[case("-1", Some(Expiry::Never))]
#[case("90", Some(Expiry::Seconds(90)))]
#[case("90s", Some(Expiry::Seconds(90)))]
#[case("5M", Some(Expiry::Seconds(300)))]
#[case("2h", Some(Expiry::Seconds(7200)))]
#[case("1D", Some(Expiry::Seconds(86_400)))]
#[case("1.5h", None)]
#[case("$expire", None)]
#[case("-5", None)]
#[case("", None)]
#[case("h", None)]
#[case("1w", None)]
#[case("99999999999999999999d", None)]
fn metadata_expire_is_read_exactly(#[case] text: &str, #[case] expected: Option<Expiry>) {
    assert_eq!(parse_expiry(text), expected);
}
