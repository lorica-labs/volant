// SPDX-License-Identifier: GPL-3.0-or-later
//! Ansible's filters, tests and lookups on top of MiniJinja's Jinja2 builtins. Each one keeps
//! Ansible's argument names and its edge cases, checked by tests/golden.

use std::path::PathBuf;

use minijinja::value::{Kwargs, Rest, ValueKind};
use minijinja::{Environment, Error, ErrorKind, State, Value};

mod collections;
mod convert;
mod int;
mod jinja;
mod json;
mod ordering;
mod python;
mod regex;
pub(super) mod surrogates;
mod text;

use collections::{SetFilter, combine, dict2items, extract, flatten, items2dict, set_filter};
use convert::{mandatory, ternary, to_bool, to_float};
use int::to_int;
pub(crate) use json::python_json;
use json::{from_yaml, to_json, to_nice_json};
use regex::{regex_escape, regex_findall, regex_replace, regex_search, regex_test};
use text::{b64decode, b64encode, basename, comment, dirname, ipwrap, quote, split, to_uuid};

use super::pymethods::format::to_str;
use super::truthy;
use super::{add_filter, add_test, add_text_filter};

#[expect(clippy::too_many_lines)]
pub fn register(
    env: &mut Environment<'static>,
    base_dir: PathBuf,
    bridge: Option<&std::sync::Arc<crate::bridge::Bridge>>,
) {
    // What a `!!binary` value loads as: its base64 text, read back as bytes.
    env.add_filter("volant_binary", |data: String| {
        volant_protocol::encoding::b64_decode(&data)
            .map(super::pymethods::bytes::Bytes::value)
            .map_err(|e| invalid(format!("Failed to convert base64 data: {e}")))
    });
    // What a YAML timestamp loads as: its ISO text, read back as a `date` or a `datetime`.
    env.add_filter("volant_date", |text: String| {
        super::clock::from_iso(&text).ok_or_else(|| invalid(format!("not a date: {text}")))
    });
    // What a `!vault` value loads as: its ciphertext, read when the value is rendered. A value
    // nothing renders is never read, so one that cannot be decrypted raises nothing until used.
    env.add_filter("volant_vault", |state: &State, ciphertext: String| {
        let plain = crate::vault::reveal(&ciphertext).map_err(|reason| {
            super::bridged::raise(crate::vault::undecryptable(&ciphertext, &reason))
        })?;
        super::lookups::taint(state);
        Ok::<_, Error>(vaulted(state, plain, &ciphertext))
    });
    add_filter(
        env,
        "vault",
        |state: &State, data: Value, secret: String, kwargs: Kwargs| {
            // Measured on ansible-core 2.19.12: only a string is vaulted, `1 | vault('pw')` fails.
            let Some(data) = data.as_str().map(str::to_owned) else {
                let class = match super::pymethods::type_of(&data) {
                    "list" => {
                        "ansible._internal._templating._lazy_containers._AnsibleLazyTemplateList"
                    }
                    "dict" => {
                        "ansible._internal._templating._lazy_containers._AnsibleLazyTemplateDict"
                    }
                    other => other,
                };
                return Err(invalid(format!(
                    "Can only vault strings, instead we got <class '{class}'>."
                )));
            };
            let id: Option<String> = kwargs.get("vault_id")?;
            let id = id.unwrap_or_else(|| "filter_default".into());
            // A salt is read as its text, as Python's `to_bytes` reads it: `salt=7` salts with
            // `b'7'`.
            let salt = kwargs
                .get::<Option<Value>>("salt")?
                .filter(|v| !v.is_none())
                .map(|v| v.to_string());
            if salt.as_deref() == Some("") {
                return Err(invalid("Empty or invalid salt passed"));
            }
            let wrap = truthy_value(kwargs.get::<Option<Value>>("wrap_object")?);
            kwargs.assert_all_used()?;
            let ciphertext = match salt {
                Some(salt) => crate::vault::encrypt_with_salt(
                    data.as_bytes(),
                    secret.as_bytes(),
                    Some(&id),
                    salt.as_bytes(),
                ),
                None => crate::vault::encrypt(data.as_bytes(), secret.as_bytes(), Some(&id))
                    .map_err(|_| invalid("Unable to encrypt."))?,
            };
            // `wrap_object=True` returns the vaulted value, plain text otherwise.
            Ok(if wrap {
                vaulted(state, ciphertext.clone(), &ciphertext)
            } else {
                Value::from(ciphertext)
            })
        },
    );
    add_filter(
        env,
        "unvault",
        |state: &State, value: Value, secret: String, kwargs: Kwargs| {
            let id: Option<String> = kwargs.get("vault_id")?;
            kwargs.assert_all_used()?;
            // A `!vault` the run cannot open is opened here with this secret, as the reference
            // opens an `EncryptedString`.
            let taken = super::context::take_vault(&value);
            let vault = taken.clone().unwrap_or_else(|| value.to_string());
            if !crate::vault::is_encrypted(vault.as_bytes()) {
                return Ok(vault);
            }
            let id = id.unwrap_or_else(|| "filter_default".into());
            let secrets = crate::vault::Secrets::labelled(vec![(id, secret.into_bytes())]);
            crate::vault::decrypt(vault.as_bytes(), &secrets)
                .map_err(|e| undecrypted(state, &value, taken.as_deref(), &e.0))
                .map(|plain| String::from_utf8_lossy(&plain).into_owned())
        },
    );
    add_test(env, "vault_encrypted", |state: &State, value: Value| {
        super::context::take_vault(&value).is_some()
            || crate::tags::get(super::tagged::tags_of(state, &value))
                .vaulted
                .is_some()
    });
    add_test(env, "vaulted_file", |path: String| {
        std::fs::File::open(&path)
            .and_then(|mut f| {
                use std::io::Read as _;
                let mut head = Vec::new();
                f.by_ref().take(14).read_to_end(&mut head)?;
                Ok(crate::vault::is_encrypted(&head))
            })
            .map_err(|_| invalid(format!("Cannot test if the file '{path}' is a vault.")))
    });
    // minijinja's own filters and tests, registered again so that an undefined input stays
    // undefined through them as well (see `add_filter`), and so that they answer under
    // `ansible.builtin.` the way the reference's Jinja builtins do (`[1] | ansible.builtin.length`
    // is 1, measured on ansible-core 2.19.12). Those this engine replaces are registered below.
    {
        use minijinja::filters as f;
        add_filter(env, "safe", f::safe);
        add_filter(env, "escape", f::escape);
        add_filter(env, "e", f::escape);
        add_filter(env, "lower", f::lower);
        add_filter(env, "upper", f::upper);
        add_filter(env, "title", f::title);
        add_filter(env, "capitalize", f::capitalize);
        add_filter(env, "replace", jinja::replace);
        add_filter(env, "length", f::length);
        add_filter(env, "count", f::length);
        add_filter(env, "dictsort", f::dictsort);
        add_filter(env, "items", f::items);
        add_filter(env, "reverse", f::reverse);
        add_filter(env, "trim", f::trim);
        add_text_filter(env, "join", f::join);
        add_filter(env, "lines", f::lines);
        add_filter(env, "round", jinja::round);
        add_filter(env, "abs", f::abs);
        add_filter(env, "attr", super::missing::attrs::attr);
        add_filter(env, "first", jinja::first);
        add_filter(env, "last", jinja::last);
        add_filter(env, "min", ordering::min);
        add_filter(env, "max", ordering::max);
        add_filter(env, "sort", ordering::sort);
        add_filter(env, "list", python::list);
        add_text_filter(env, "string", string);
        add_filter(env, "batch", f::batch);
        add_filter(env, "slice", f::slice);
        add_text_filter(env, "sum", python::sum);
        add_filter(env, "indent", python::indent);
        add_filter(env, "select", f::select);
        add_filter(env, "reject", f::reject);
        add_filter(env, "selectattr", super::missing::attrs::selectattr);
        add_filter(env, "rejectattr", super::missing::attrs::rejectattr);
        add_filter(env, "map", super::missing::map_naming);
        add_filter(env, "groupby", f::groupby);
        add_filter(env, "unique", ordering::unique);
        add_filter(env, "chain", f::chain);
        add_filter(env, "zip", python::zip);
        add_filter(env, "pprint", python::pprint);
        add_filter(env, "format", super::pymethods::format_filter);
    }
    {
        use minijinja::tests as t;
        add_test(env, "undefined", t::is_undefined);
        add_test(env, "defined", t::is_defined);
        add_test(env, "none", t::is_none);
        add_test(env, "safe", t::is_safe);
        add_test(env, "escaped", t::is_safe);
        add_test(env, "boolean", t::is_boolean);
        add_test(env, "odd", t::is_odd);
        add_test(env, "even", t::is_even);
        add_test(env, "divisibleby", t::is_divisibleby);
        add_test(env, "number", |v: Value| {
            t::is_number(&v) || super::bigint::is_big(&v)
        });
        for name in ["integer", "int"] {
            add_test(env, name, |v: Value| {
                t::is_integer(&v) || super::bigint::is_big(&v)
            });
        }
        add_test(env, "float", t::is_float);
        add_test(env, "string", t::is_string);
        add_test(env, "sequence", python::is_sequence);
        add_test(env, "iterable", t::is_iterable);
        add_test(env, "mapping", t::is_mapping);
        add_test(env, "startingwith", t::is_startingwith);
        add_test(env, "endingwith", t::is_endingwith);
        // Jinja2 tests `str(value)`, so `['A'] is upper` is true; minijinja fails every value
        // that is not a string.
        add_test(env, "lower", |v: Value| {
            t::is_lower(&Value::from(to_str(&v)))
        });
        add_test(env, "upper", |v: Value| {
            t::is_upper(&Value::from(to_str(&v)))
        });
        add_test(env, "sameas", t::is_sameas);
        for name in ["eq", "equalto", "=="] {
            add_test(env, name, t::is_eq);
        }
        for name in ["ne", "!="] {
            add_test(env, name, t::is_ne);
        }
        for name in ["lt", "lessthan", "<"] {
            add_test(env, name, t::is_lt);
        }
        for name in ["le", "<="] {
            add_test(env, name, t::is_le);
        }
        for name in ["gt", "greaterthan", ">"] {
            add_test(env, name, t::is_gt);
        }
        for name in ["ge", ">="] {
            add_test(env, name, t::is_ge);
        }
        add_test(env, "in", python::is_in);
        add_test(env, "true", t::is_true);
        add_test(env, "false", t::is_false);
        add_test(env, "filter", t::is_filter);
        add_test(env, "test", t::is_test);
    }

    add_filter(env, "default", default);
    add_filter(env, "d", default);
    add_filter(env, "bool", to_bool);
    add_filter(env, "int", to_int);
    add_filter(env, "float", to_float);
    add_filter(env, "mandatory", mandatory);
    add_filter(env, "ternary", ternary);
    add_filter(env, "combine", combine);
    add_filter(env, "dict2items", dict2items);
    add_filter(env, "subelements", collections::subelements);
    add_filter(env, "items2dict", items2dict);
    add_filter(env, "to_json", to_json);
    add_filter(env, "to_nice_json", to_nice_json);
    add_filter(env, "from_json", json::from_json_with_profile);
    add_filter(env, "basename", basename);
    add_filter(env, "dirname", dirname);
    add_filter(env, "split", split);
    add_filter(env, "regex_replace", regex_replace);
    add_filter(env, "regex_search", regex_search);
    add_filter(env, "regex_findall", regex_findall);
    add_filter(env, "b64decode", b64decode);
    add_filter(env, "b64encode", b64encode);
    add_filter(env, "comment", comment);
    add_filter(env, "difference", |a: Value, b: Value| {
        set_filter(&a, &b, SetFilter::Difference)
    });
    add_filter(env, "intersect", |a: Value, b: Value| {
        set_filter(&a, &b, SetFilter::Intersect)
    });
    add_filter(env, "union", |a: Value, b: Value| {
        set_filter(&a, &b, SetFilter::Union)
    });
    add_filter(env, "flatten", flatten);
    add_filter(env, "from_yaml", from_yaml);
    add_filter(env, "to_uuid", to_uuid);
    // Measured on ansible-core 2.19.12: `nope | type_debug` is `UndefinedMarker`.
    add_filter(env, "type_debug", |v: Value| {
        if v.is_undefined() {
            "UndefinedMarker"
        } else if let Some(at) = v.downcast_object_ref::<super::clock::DateTime>() {
            if at.is_date() { "date" } else { "datetime" }
        } else if v.downcast_object_ref::<super::clock::TimeDelta>().is_some() {
            "timedelta"
        } else if v.is_tuple() {
            "tuple"
        } else if super::omit::is(&v) {
            "_OmitType"
        } else if super::pymethods::bound::is(&v) {
            "builtin_function_or_method"
        } else if super::pymethods::bytes::of(&v).is_some() {
            "bytes"
        } else if let Some(class) = super::protomatter::object_type(&v) {
            class
        } else {
            super::type_name(&json(&v))
        }
    });
    add_text_filter(env, "quote", quote);
    add_filter(env, "regex_escape", regex_escape);
    add_filter(env, "extract", extract);
    // Not through `add_filter`: `ansible.utils.ipwrap` is a collection filter, and the reference
    // never exposes it as `ansible.builtin.ipwrap`.
    env.add_filter(
        "ansible.utils.ipwrap",
        super::undefined_through("ipwrap", ipwrap),
    );
    super::yaml_dump::register(env);

    super::test_plugins::register(env);
    add_test(env, "truthy", truthy_test);
    // A method `attr` read, or the `dict` global and its `fromkeys`. A global function such as
    // `lookup` is no Python value here and reads as not callable.
    add_test(env, "callable", |v: Value| {
        v.kind() == ValueKind::Plain
            && super::globals::unstorable(&v)
                .is_some_and(|(k, _)| matches!(k, "type" | "builtin_function_or_method"))
    });
    // `math.isnan`; a value that is no number is not a NaN, as the reference's test answers.
    add_test(env, "isnan", |v: Value| {
        v.kind() == ValueKind::Number && f64::try_from(v).is_ok_and(f64::is_nan)
    });
    add_test(
        env,
        "falsy",
        |v: Value, convert: Option<bool>, kwargs: Kwargs| {
            truthy_test(v, convert, kwargs).map(|t| !t)
        },
    );
    for name in ["match", "search", "regex"] {
        add_test(
            env,
            name,
            move |v: Value, rest: Rest<Value>, kwargs: Kwargs| regex_test(&v, &rest, &kwargs, name),
        );
    }
    // `item in seq`: a substring of a string, a key of a mapping, an element of anything else.
    add_test(env, "contains", |seq: Value, item: Value| {
        if let (Some(text), Some(needle)) = (seq.as_str(), item.as_str()) {
            return text.contains(needle);
        }
        if seq.kind() == ValueKind::Map {
            return seq.get_item(&item).is_ok_and(|v| !v.is_undefined());
        }
        seq.try_iter().is_ok_and(|mut it| it.any(|x| x == item))
    });

    super::lookups::register(env, base_dir, bridge);

    super::pymethods::register(env);
}

fn json(v: &Value) -> serde_json::Value {
    super::bigint::to_json(v).unwrap_or(serde_json::Value::Null)
}

/// `json`, for a filter whose result carries the value on. An undefined value inside it would
/// come out as `null`; measured on ansible-core 2.19.12, `{'k': nope} | dict2items`,
/// `[[nope]] | flatten` and `{'a': 1} | combine({'k': nope})` are undefined reads.
fn data(v: &Value) -> Result<serde_json::Value, Error> {
    if super::holds_undefined(v) {
        return Err(Error::from(ErrorKind::UndefinedError));
    }
    if super::pymethods::bytes::holds(v) {
        return Err(invalid("this filter does not take bytes yet"));
    }
    Ok(json(v))
}

fn from_json_value(v: serde_json::Value) -> Value {
    super::bigint::to_template(&v)
}

/// `truthy(value, convert_bool=False)`: with `convert_bool`, a text `boolean` reads (`'on'`,
/// `'off'`, `'no'`...) counts as that boolean, and anything else by its truth.
fn truthy_test(v: Value, convert: Option<bool>, kwargs: Kwargs) -> Result<bool, Error> {
    let convert = match convert {
        Some(c) => c,
        None => kwargs.get::<Option<bool>>("convert_bool")?.unwrap_or(false),
    };
    kwargs.assert_all_used()?;
    let v = json(&v);
    if convert && let serde_json::Value::String(text) = &v {
        match text.trim().to_lowercase().as_str() {
            "y" | "yes" | "on" | "1" | "true" | "t" => return Ok(true),
            "n" | "no" | "off" | "0" | "false" | "f" => return Ok(false),
            _ => {}
        }
    }
    Ok(truthy(&v))
}

fn truthy_value(value: Option<Value>) -> bool {
    value.is_some_and(|v| v.is_true())
}

fn invalid(msg: impl Into<String>) -> Error {
    Error::new(ErrorKind::InvalidOperation, msg.into())
}

/// `default(value, other='', boolean=False)`: `other` when `value` is undefined, or when
/// `boolean` is set and `value` is false-y. The arguments are read as they were passed, so that
/// `default(none)` gives `None` (measured on ansible-core 2.19.12) where `Option` would read
/// "not given". Either may also be passed by its name, `default_value` and `boolean`, as Jinja's
/// `do_default` takes them: measured, `false | default('passed', boolean=true)` is `passed`.
fn default(value: Value, args: Rest<Value>, kwargs: Kwargs) -> Result<Value, Error> {
    let named_other = kwargs.get::<Option<Value>>("default_value")?;
    let named_boolean = kwargs.get::<Option<Value>>("boolean")?;
    kwargs.assert_all_used()?;
    let (other, boolean) = match args.as_slice() {
        [] => (Value::from(""), false),
        [other] => (other.clone(), false),
        [other, boolean] => (other.clone(), boolean.is_true()),
        _ => {
            return Err(Error::new(
                ErrorKind::TooManyArguments,
                "default() takes at most 2 arguments",
            ));
        }
    };
    let other = named_other.unwrap_or(other);
    let boolean = named_boolean.map_or(boolean, |b| b.is_true());
    Ok(
        if value.is_undefined() || (boolean && !truthy(&json(&value))) {
            other
        } else {
            value
        },
    )
}

#[cfg(test)]
mod tests;

/// `string`, which prints a `range` or a `datetime` as Python does and leaves every other value
/// to MiniJinja.
fn string(state: &State, value: Value) -> Result<Value, Error> {
    // Python's `str` of a float: `nan`, `inf`, `1e+16`.
    if value.kind() == ValueKind::Number && !value.is_integer() {
        return Ok(Value::from(to_str(&value)));
    }
    if super::pymethods::format::holds_tuple(&value) {
        return Ok(Value::from(super::pymethods::format::repr(&value)));
    }
    if value.downcast_object_ref::<super::env::Range>().is_some()
        || value
            .downcast_object_ref::<super::clock::DateTime>()
            .is_some()
    {
        return Ok(Value::from(
            super::env::container_repr(&value).unwrap_or_default(),
        ));
    }
    // A list or mapping that holds a `!vault` the run cannot open reads it to print it.
    if matches!(value.kind(), ValueKind::Seq | ValueKind::Map)
        && let Some(failed) = super::bigint::to_json(&value)
            .ok()
            .and_then(|json| crate::vault::unread(&json))
    {
        return Err(super::bridged::raise(failed));
    }
    minijinja::filters::string(state, &value)
}

/// The failure of `unvault` on `value`, whose ciphertext `secret` does not open: measured on
/// ansible-core 2.19.12, `Unable to decrypt.` caused by the cipher's reason, at the place the
/// value is written.
fn undecrypted(state: &State, value: &Value, taken: Option<&str>, reason: &str) -> Error {
    let cause = crate::vault::sentence(reason);
    let origin = crate::tags::get(super::tagged::tags_of(state, value))
        .origin
        .and_then(crate::tags::origin_place)
        .map(|(path, line, col)| crate::playbook::Origin {
            path,
            line: line as usize,
            col: col as usize,
        });
    crate::vault::fail_at(&cause, origin, taken);
    let message = format!("Unable to decrypt: {cause}");
    crate::bridge::remember_chain(&message, vec!["Unable to decrypt.".into(), cause]);
    invalid(message)
}

/// `text`, tagged `VaultedValue` with the ciphertext it was decrypted from or encrypted to.
fn vaulted(state: &State, text: String, ciphertext: &str) -> Value {
    let out = Value::from(text);
    let set = crate::tags::TagSet {
        vaulted: Some(std::sync::Arc::from(ciphertext)),
        ..crate::tags::TagSet::default()
    };
    super::tagged::tag(state, &out, crate::tags::intern(set));
    out
}
