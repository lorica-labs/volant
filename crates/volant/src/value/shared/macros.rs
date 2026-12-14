// SPDX-License-Identifier: GPL-3.0-or-later
//! `json!` for [`super::Value`]. The token muncher is `serde_json`'s (MIT or Apache-2.0); what
//! differs is that a value, or a list or mapping of values, written into it is shared, not
//! serialized and copied.

#![allow(
    unused_macros,
    unused_imports,
    dead_code,
    reason = "the controller takes this type in the next step"
)]

use std::sync::Arc;

use serde::Serialize;

use super::{Map, Value};

/// An expression written into `json!`. The inherent methods below win over [`Serialized`] by
/// method resolution, so what already holds values is shared.
pub(crate) struct Wrap<'a, T: ?Sized>(pub &'a T);

macro_rules! shared_as {
    ($($ty:ty => $make:expr;)*) => {$(
        impl Wrap<'_, $ty> {
            pub(crate) fn shared(&self) -> Value {
                let make: fn(&$ty) -> Value = $make;
                make(self.0)
            }
        }
    )*};
}

shared_as! {
    Value => Clone::clone;
    &Value => |v| (*v).clone();
    Vec<Value> => |v| Value::Array(Arc::new(v.clone()));
    &Vec<Value> => |v| Value::Array(Arc::new((*v).clone()));
    Map => |m| m.clone().into();
    &Map => |m| (*m).clone().into();
    Option<Value> => |v| v.clone().unwrap_or_default();
}

pub(crate) trait Serialized {
    fn shared(&self) -> Value;
}

impl<T: Serialize + ?Sized> Serialized for Wrap<'_, T> {
    fn shared(&self) -> Value {
        super::to_value(self.0).expect("a value written into json! serializes")
    }
}

macro_rules! json {
    ($($json:tt)+) => {
        $crate::value::shared::macros::json_internal!($($json)+)
    };
}

macro_rules! json_internal {
    //////////////////////////////////////////////////////////////////////////
    // TT muncher for parsing the inside of an array [...]. Produces a vec![...]
    // of the elements.
    //
    // Must be invoked as: $crate::value::shared::macros::json_internal!(@array [] $($tt)*)
    //////////////////////////////////////////////////////////////////////////

    // Done with trailing comma.
    (@array [$($elems:expr,)*]) => {
        vec![$($elems,)*]
    };

    // Done without trailing comma.
    (@array [$($elems:expr),*]) => {
        vec![$($elems),*]
    };

    // Next element is `null`.
    (@array [$($elems:expr,)*] null $($rest:tt)*) => {
        $crate::value::shared::macros::json_internal!(@array [$($elems,)* $crate::value::shared::macros::json_internal!(null)] $($rest)*)
    };

    // Next element is `true`.
    (@array [$($elems:expr,)*] true $($rest:tt)*) => {
        $crate::value::shared::macros::json_internal!(@array [$($elems,)* $crate::value::shared::macros::json_internal!(true)] $($rest)*)
    };

    // Next element is `false`.
    (@array [$($elems:expr,)*] false $($rest:tt)*) => {
        $crate::value::shared::macros::json_internal!(@array [$($elems,)* $crate::value::shared::macros::json_internal!(false)] $($rest)*)
    };

    // Next element is an array.
    (@array [$($elems:expr,)*] [$($array:tt)*] $($rest:tt)*) => {
        $crate::value::shared::macros::json_internal!(@array [$($elems,)* $crate::value::shared::macros::json_internal!([$($array)*])] $($rest)*)
    };

    // Next element is a map.
    (@array [$($elems:expr,)*] {$($map:tt)*} $($rest:tt)*) => {
        $crate::value::shared::macros::json_internal!(@array [$($elems,)* $crate::value::shared::macros::json_internal!({$($map)*})] $($rest)*)
    };

    // Next element is an expression followed by comma.
    (@array [$($elems:expr,)*] $next:expr, $($rest:tt)*) => {
        $crate::value::shared::macros::json_internal!(@array [$($elems,)* $crate::value::shared::macros::json_internal!($next),] $($rest)*)
    };

    // Last element is an expression with no trailing comma.
    (@array [$($elems:expr,)*] $last:expr) => {
        $crate::value::shared::macros::json_internal!(@array [$($elems,)* $crate::value::shared::macros::json_internal!($last)])
    };

    // Comma after the most recent element.
    (@array [$($elems:expr),*] , $($rest:tt)*) => {
        $crate::value::shared::macros::json_internal!(@array [$($elems,)*] $($rest)*)
    };

    // Unexpected token after most recent element.
    (@array [$($elems:expr),*] $unexpected:tt $($rest:tt)*) => {
        $crate::value::shared::macros::json_unexpected!($unexpected)
    };

    //////////////////////////////////////////////////////////////////////////
    // TT muncher for parsing the inside of an object {...}. Each entry is
    // inserted into the given map variable.
    //
    // Must be invoked as: $crate::value::shared::macros::json_internal!(@object $map () ($($tt)*) ($($tt)*))
    //
    // We require two copies of the input tokens so that we can match on one
    // copy and trigger errors on the other copy.
    //////////////////////////////////////////////////////////////////////////

    // Done.
    (@object $object:ident () () ()) => {};

    // Insert the current entry followed by trailing comma.
    (@object $object:ident [$($key:tt)+] ($value:expr) , $($rest:tt)*) => {
        let _ = $object.insert(($($key)+).into(), $value);
        $crate::value::shared::macros::json_internal!(@object $object () ($($rest)*) ($($rest)*));
    };

    // Current entry followed by unexpected token.
    (@object $object:ident [$($key:tt)+] ($value:expr) $unexpected:tt $($rest:tt)*) => {
        $crate::value::shared::macros::json_unexpected!($unexpected);
    };

    // Insert the last entry without trailing comma.
    (@object $object:ident [$($key:tt)+] ($value:expr)) => {
        let _ = $object.insert(($($key)+).into(), $value);
    };

    // Next value is `null`.
    (@object $object:ident ($($key:tt)+) (: null $($rest:tt)*) $copy:tt) => {
        $crate::value::shared::macros::json_internal!(@object $object [$($key)+] ($crate::value::shared::macros::json_internal!(null)) $($rest)*);
    };

    // Next value is `true`.
    (@object $object:ident ($($key:tt)+) (: true $($rest:tt)*) $copy:tt) => {
        $crate::value::shared::macros::json_internal!(@object $object [$($key)+] ($crate::value::shared::macros::json_internal!(true)) $($rest)*);
    };

    // Next value is `false`.
    (@object $object:ident ($($key:tt)+) (: false $($rest:tt)*) $copy:tt) => {
        $crate::value::shared::macros::json_internal!(@object $object [$($key)+] ($crate::value::shared::macros::json_internal!(false)) $($rest)*);
    };

    // Next value is an array.
    (@object $object:ident ($($key:tt)+) (: [$($array:tt)*] $($rest:tt)*) $copy:tt) => {
        $crate::value::shared::macros::json_internal!(@object $object [$($key)+] ($crate::value::shared::macros::json_internal!([$($array)*])) $($rest)*);
    };

    // Next value is a map.
    (@object $object:ident ($($key:tt)+) (: {$($map:tt)*} $($rest:tt)*) $copy:tt) => {
        $crate::value::shared::macros::json_internal!(@object $object [$($key)+] ($crate::value::shared::macros::json_internal!({$($map)*})) $($rest)*);
    };

    // Next value is an expression followed by comma.
    (@object $object:ident ($($key:tt)+) (: $value:expr , $($rest:tt)*) $copy:tt) => {
        $crate::value::shared::macros::json_internal!(@object $object [$($key)+] ($crate::value::shared::macros::json_internal!($value)) , $($rest)*);
    };

    // Last value is an expression with no trailing comma.
    (@object $object:ident ($($key:tt)+) (: $value:expr) $copy:tt) => {
        $crate::value::shared::macros::json_internal!(@object $object [$($key)+] ($crate::value::shared::macros::json_internal!($value)));
    };

    // Missing value for last entry. Trigger a reasonable error message.
    (@object $object:ident ($($key:tt)+) (:) $copy:tt) => {
        // "unexpected end of macro invocation"
        $crate::value::shared::macros::json_internal!();
    };

    // Missing colon and value for last entry. Trigger a reasonable error
    // message.
    (@object $object:ident ($($key:tt)+) () $copy:tt) => {
        // "unexpected end of macro invocation"
        $crate::value::shared::macros::json_internal!();
    };

    // Misplaced colon. Trigger a reasonable error message.
    (@object $object:ident () (: $($rest:tt)*) ($colon:tt $($copy:tt)*)) => {
        // Takes no arguments so "no rules expected the token `:`".
        $crate::value::shared::macros::json_unexpected!($colon);
    };

    // Found a comma inside a key. Trigger a reasonable error message.
    (@object $object:ident ($($key:tt)*) (, $($rest:tt)*) ($comma:tt $($copy:tt)*)) => {
        // Takes no arguments so "no rules expected the token `,`".
        $crate::value::shared::macros::json_unexpected!($comma);
    };

    // Key is fully parenthesized. This avoids clippy double_parens false
    // positives because the parenthesization may be necessary here.
    (@object $object:ident () (($key:expr) : $($rest:tt)*) $copy:tt) => {
        $crate::value::shared::macros::json_internal!(@object $object ($key) (: $($rest)*) (: $($rest)*));
    };

    // Refuse to absorb colon token into key expression.
    (@object $object:ident ($($key:tt)*) (: $($unexpected:tt)+) $copy:tt) => {
        $crate::value::shared::macros::json_expect_expr_comma!($($unexpected)+);
    };

    // Munch a token into the current key.
    (@object $object:ident ($($key:tt)*) ($tt:tt $($rest:tt)*) $copy:tt) => {
        $crate::value::shared::macros::json_internal!(@object $object ($($key)* $tt) ($($rest)*) ($($rest)*));
    };

    //////////////////////////////////////////////////////////////////////////
    // The main implementation.
    //
    // Must be invoked as: $crate::value::shared::macros::json_internal!($($json)+)
    //////////////////////////////////////////////////////////////////////////

    (null) => {
        $crate::value::shared::Value::Null
    };

    (true) => {
        $crate::value::shared::Value::Bool(true)
    };

    (false) => {
        $crate::value::shared::Value::Bool(false)
    };

    ([]) => {
        $crate::value::shared::Value::Array(Default::default())
    };

    ([ $($tt:tt)+ ]) => {
        $crate::value::shared::Value::Array(std::sync::Arc::new($crate::value::shared::macros::json_internal!(@array [] $($tt)+)))
    };

    ({}) => {
        $crate::value::shared::Value::Object(Default::default())
    };

    ({ $($tt:tt)+ }) => {
        $crate::value::shared::Value::Object(std::sync::Arc::new({
            let mut object = $crate::value::shared::Map::new();
            $crate::value::shared::macros::json_internal!(@object object () ($($tt)+) ($($tt)+));
            object
        }))
    };

    // Any Serialize type: numbers, strings, struct literals, variables etc.
    // Must be below every other rule.
    ($other:expr) => {
        {
            #[allow(unused_imports)]
            use $crate::value::shared::macros::Serialized as _;
            $crate::value::shared::macros::Wrap(&$other).shared()
        }
    };
}

macro_rules! json_unexpected {
    () => {};
}

macro_rules! json_expect_expr_comma {
    ($e:expr , $($tt:tt)*) => {};
}

pub(crate) use {json, json_expect_expr_comma, json_internal, json_unexpected};
