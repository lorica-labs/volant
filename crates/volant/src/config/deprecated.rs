// SPDX-License-Identifier: GPL-3.0-or-later
//! The settings ansible-core 2.19.12 deprecates, and the deprecation each one set prints when a
//! run starts.

/// Why a setting or one of its sources is deprecated, and the version that removes it.
struct Why {
    why: &'static str,
    alternatives: &'static str,
    version: &'static str,
}

/// One setting of `base.yml` with a deprecation: its name, its environment variables and its
/// `ansible.cfg` keys in the order the reference reads them, each with its own deprecation if it
/// has one, and the deprecation of the setting itself.
struct Entry {
    name: &'static str,
    env: &'static [(&'static str, Option<Why>)],
    ini: &'static [(&'static str, &'static str, Option<Why>)],
    deprecated: Option<Why>,
}

const NO_USE: &str = "This option is no longer used in the Ansible Core code base.";
const NO_ALTERNATIVE: &str = "There is no alternative at the moment. A different mechanism would have to be implemented in the current code base.";
const MOVED: &str = "This option was moved to the plugin itself";
const PLUGIN_OPTION: &str = "Use the option from the plugin itself.";
const TESTING: Why = Why {
    why: "for testing",
    alternatives: "nothing",
    version: "3.30",
};

const fn why(why: &'static str, alternatives: &'static str, version: &'static str) -> Option<Why> {
    Some(Why {
        why,
        alternatives,
        version,
    })
}

/// In `base.yml` order, which is the order the reference warns in.
const ENTRIES: &[Entry] = &[
    Entry {
        name: "ANSIBLE_CONNECTION_PATH",
        env: &[("ANSIBLE_CONNECTION_PATH", None)],
        ini: &[("persistent_connection", "ansible_connection_path", None)],
        deprecated: why("This setting has no effect.", "none", "2.22"),
    },
    Entry {
        name: "DEFAULT_ALLOW_UNSAFE_LOOKUPS",
        env: &[],
        ini: &[("defaults", "allow_unsafe_lookups", None)],
        deprecated: why(
            NO_USE,
            "Lookup plugins are responsible for tagging strings containing templates to allow evaluation as a template.",
            "2.23",
        ),
    },
    Entry {
        name: "DEFAULT_JINJA2_EXTENSIONS",
        env: &[("ANSIBLE_JINJA2_EXTENSIONS", None)],
        ini: &[("defaults", "jinja2_extensions", None)],
        deprecated: why(
            "Jinja2 extensions have been deprecated",
            "Ansible-supported Jinja plugins (tests, filters, lookups)",
            "2.23",
        ),
    },
    Entry {
        name: "DEFAULT_JINJA2_NATIVE",
        env: &[("ANSIBLE_JINJA2_NATIVE", None)],
        ini: &[("defaults", "jinja2_native", None)],
        deprecated: why(
            NO_USE,
            "Jinja2 native mode is now the default and only option.",
            "2.23",
        ),
    },
    Entry {
        name: "DEFAULT_LIBVIRT_LXC_NOSECLABEL",
        env: &[("ANSIBLE_LIBVIRT_LXC_NOSECLABEL", None)],
        ini: &[("selinux", "libvirt_lxc_noseclabel", None)],
        deprecated: why(MOVED, PLUGIN_OPTION, "2.22"),
    },
    Entry {
        name: "DEFAULT_MANAGED_STR",
        env: &[],
        ini: &[("defaults", "ansible_managed", None)],
        deprecated: why(
            "The `ansible_managed` variable can be set just like any other variable, or a different variable can be used.",
            "Set the `ansible_managed` variable, or use any custom variable in templates.",
            "2.23",
        ),
    },
    Entry {
        name: "DEFAULT_NULL_REPRESENTATION",
        env: &[("ANSIBLE_NULL_REPRESENTATION", None)],
        ini: &[("defaults", "null_representation", None)],
        deprecated: why(NO_USE, NO_ALTERNATIVE, "2.23"),
    },
    Entry {
        name: "DEFAULT_UNDEFINED_VAR_BEHAVIOR",
        env: &[("ANSIBLE_ERROR_ON_UNDEFINED_VARS", None)],
        ini: &[("defaults", "error_on_undefined_vars", None)],
        deprecated: why(NO_USE, NO_ALTERNATIVE, "2.23"),
    },
    Entry {
        name: "PARAMIKO_HOST_KEY_AUTO_ADD",
        env: &[("ANSIBLE_PARAMIKO_HOST_KEY_AUTO_ADD", None)],
        ini: &[("paramiko_connection", "host_key_auto_add", None)],
        deprecated: why(MOVED, PLUGIN_OPTION, "2.20"),
    },
    Entry {
        name: "PARAMIKO_LOOK_FOR_KEYS",
        env: &[("ANSIBLE_PARAMIKO_LOOK_FOR_KEYS", None)],
        ini: &[("paramiko_connection", "look_for_keys", None)],
        deprecated: why(MOVED, PLUGIN_OPTION, "2.20"),
    },
    Entry {
        name: "STRING_TYPE_FILTERS",
        env: &[("ANSIBLE_STRING_TYPE_FILTERS", None)],
        ini: &[("jinja2", "dont_type_filters", None)],
        deprecated: why(
            "This option has no effect.",
            "None; native types returned from filters are always preserved.",
            "2.23",
        ),
    },
    Entry {
        name: "_TEMPLAR_SANDBOX_MODE",
        env: &[("_ANSIBLE_TEMPLAR_SANDBOX_MODE", None)],
        ini: &[],
        deprecated: why(
            "controlling sandbox behavior is a temporary workaround",
            "none",
            "2.23",
        ),
    },
    // The two entries ansible-core keeps for its own tests of these deprecations.
    Entry {
        name: "_Z_TEST_ENTRY",
        env: &[
            ("ANSIBLE_TEST_ENTRY", None),
            ("ANSIBLE_TEST_ENTRY_D", Some(TESTING)),
        ],
        ini: &[
            ("testing", "valid", None),
            ("testing", "deprecated", Some(TESTING)),
        ],
        deprecated: None,
    },
    Entry {
        name: "_Z_TEST_ENTRY_2",
        env: &[("ANSIBLE_TEST_ENTRY2", None)],
        ini: &[("testing", "valid2", None)],
        deprecated: Some(TESTING),
    },
];

/// The deprecation each set setting prints, given which environment variables and which
/// `ansible.cfg` keys are set. As the reference reads them: the environment first, every variable
/// of it that is set, then, when none is, every key of the file that is.
pub(super) fn notices(env: impl Fn(&str) -> bool, ini: impl Fn(&str, &str) -> bool) -> Vec<String> {
    let mut out = Vec::new();
    for entry in ENTRIES {
        let mut set = false;
        for (var, why) in entry.env.iter().filter(|(var, _)| env(var)) {
            set = true;
            out.extend(why.as_ref().map(|w| notice(var, w)));
        }
        if !set {
            for (section, key, why) in entry.ini.iter().filter(|(s, k, _)| ini(s, k)) {
                set = true;
                out.extend(
                    why.as_ref()
                        .map(|w| notice(&format!("[{section}]{key}"), w)),
                );
            }
        }
        if set {
            out.extend(entry.deprecated.as_ref().map(|w| notice(entry.name, w)));
        }
    }
    out
}

fn notice(name: &str, why: &Why) -> String {
    let alternatives = why.alternatives.trim_end_matches('.');
    format!(
        "{name} option. Reason: {}\nAlternatives: {alternatives}. This feature will be removed from ansible-core version {}.",
        why.why, why.version
    )
}
