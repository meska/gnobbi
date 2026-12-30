//! Host-side test of the purpose -> UIKit traits mapping (the iOS view itself needs a device).
#![allow(dead_code)]

// Stand-in for `crate::window::ImePurpose` (same variants), so the iOS module compiles on the host.
mod window {
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum ImePurpose {
        Normal,
        Message,
        Password,
        Terminal,
        Username,
        Url,
        LoginPassword,
        Search,
    }
}

#[path = "../src/platform_impl/ios/ime_traits.rs"]
mod ime_traits;

use ime_traits::{forwards_to_view, is_autofill_value, split_autofill, traits, Credential};
use window::ImePurpose::*;

#[test]
fn only_the_sign_in_fields_use_the_native_pair() {
    assert_eq!(traits(Username).credential, Some(Credential::Username));
    assert_eq!(traits(LoginPassword).credential, Some(Credential::Password));
    for p in [Normal, Message, Password, Terminal, Url, Search] {
        assert_eq!(traits(p).credential, None, "{p:?}");
    }
}

#[test]
fn typed_text_is_forwarded_and_autofill_stays_in_the_native_field() {
    for password in [false, true] {
        assert!(forwards_to_view(password, "a"));
        assert!(!forwards_to_view(password, "hunter2"), "whole value: AutoFill");
        assert!(!forwards_to_view(password, ""), "deletion: left to UIKit");
    }
    assert!(forwards_to_view(false, ".com"), "email keyboard shortcut is typed text");
}

#[test]
fn only_the_server_asks_for_the_url_content_type() {
    for p in [Normal, Password, Terminal, Username, Url, LoginPassword, Search] {
        assert_eq!(traits(p).url, p == Url, "{p:?}");
    }
}

#[test]
fn secrets_stay_internal_and_raw() {
    assert!(traits(Password).secret && traits(LoginPassword).secret);
    assert!(!traits(Username).secret && !traits(Normal).secret);
    assert!(traits(Username).raw && traits(Url).raw && traits(Password).raw && !traits(Normal).raw);
}

#[test]
fn images_require_explicit_message_purpose() {
    for purpose in [Normal, Message, Password, Terminal, Username, Url, LoginPassword, Search] {
        assert_eq!(traits(purpose).images, purpose == Message);
    }
    assert!(!traits(Message).secret);
    assert_eq!(traits(Message).credential, None);
}

fn some(s: &str) -> Option<String> {
    Some(s.to_owned())
}

#[test]
fn autofill_values_go_to_their_own_field() {
    assert_eq!(split_autofill(some("afuser"), some("hunter2"), None), (some("afuser"), some("hunter2")));
    assert_eq!(split_autofill(some("afuser"), None, None), (some("afuser"), None), "username only: password untouched");
    assert_eq!(split_autofill(None, some("hunter2"), None), (None, some("hunter2")));
}

#[test]
fn username_glued_before_the_password_is_cut_off() {
    // Second AutoFill on the password field: username + password both landed in the password proxy.
    assert_eq!(split_autofill(None, some("afuserhunter2"), Some("afuser")), (None, some("hunter2")));
    assert_eq!(split_autofill(some("afuser"), some("afuserhunter2"), None), (some("afuser"), some("hunter2")));
    assert_eq!(split_autofill(None, some("afuser"), Some("afuser")), (None, None), "only the username arrived there");
    assert_eq!(split_autofill(None, some("hunter2"), Some("afuser")), (None, some("hunter2")));
    assert_eq!(split_autofill(None, some("hunter2"), Some("")), (None, some("hunter2")), "no known username: nothing to cut");
}

#[test]
fn search_and_the_sign_in_fields_never_autocorrect() {
    for p in [Search, Username, Url, LoginPassword, Password, Terminal] {
        assert!(traits(p).raw, "{p:?}");
    }
    // Message and Normal keep autocorrection: the composer needs it.
    for p in [Normal, Message] {
        assert!(!traits(p).raw, "{p:?}");
    }
    for p in [Normal, Message, Password, Terminal, Username, Url, LoginPassword] {
        assert!(!traits(p).search, "{p:?}");
    }
    assert!(traits(Search).search && !traits(Search).secret && traits(Search).credential.is_none() && !traits(Search).images);
}

#[test]
fn only_the_sign_in_username_shows_the_at_sign_on_the_first_keyboard_page() {
    for p in [Normal, Message, Password, Terminal, Username, Url, LoginPassword, Search] {
        assert_eq!(traits(p).email_keyboard, p == Username, "{p:?}");
    }
}

#[test]
fn email_keyboard_shortcut_appends_and_autofill_still_replaces() {
    // Field value after one `insertText:` on the username proxy, as the sign-in form would apply it.
    let apply = |field: &str, text: &str| if is_autofill_value(false, text) { text.to_owned() } else { format!("{field}{text}") };
    assert_eq!(apply("@marco:example", ".com"), "@marco:example.com");
    assert_eq!(apply("@marco:example", ".it"), "@marco:example.it");
    assert_eq!(apply("@marco:example", "@marco:other.org"), "@marco:other.org");
    assert_eq!(apply("", "marco"), "marco");
    assert!(!is_autofill_value(false, "m"));
    // The password proxy never sees keyboard shortcuts: any whole value is AutoFill.
    assert!(is_autofill_value(true, ".secret1"));
}

#[test]
fn proxy_keyboard_is_wired_to_the_tested_traits() {
    let src = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/src/platform_impl/ios/view.rs")).unwrap();
    // Override and real trait both read `field_traits(..).email_keyboard`.
    assert!(src.matches("field_traits(*self.ivars()).email_keyboard").count() == 1);
    assert!(src.contains("field_traits(secure).email_keyboard"));
    assert!(src.contains("sel!(setKeyboardType:)"));
}

// UIKit never calls a `UITextField` subclass's `-insertText:` for keyboard input: typing must be read from the delegate.
#[test]
fn typing_is_read_from_the_field_delegate() {
    let src = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/src/platform_impl/ios/view.rs")).unwrap();
    for needle in [
        "#[method(textField:shouldChangeCharactersInRange:replacementString:)]",
        "#[method(textFieldShouldReturn:)]",
        "#[method(textFieldDidChangeSelection:)]",
        "setDelegate: &*field",
        "forwards_to_view(*self.ivars(), &text.to_string())",
    ] {
        assert!(src.contains(needle), "{needle}");
    }
}

// A secret or exact field must receive text as typed or pasted: every UIKit helper that rewrites it is off, on the main view
// and on the hidden sign-in fields.
#[test]
fn raw_fields_turn_off_every_rewriting_helper() {
    let src = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/src/platform_impl/ios/view.rs")).unwrap();
    let (proxy, main) = src.split_once("unsafe impl UITextInputTraits for WinitView").unwrap();
    let main = main.split("unsafe impl UIKeyInput for WinitView").next().unwrap();
    for method in ["autocorrectionType", "spellCheckingType", "smartQuotesType", "smartDashesType", "smartInsertDeleteType", "inlinePredictionType"] {
        let marker = format!("#[method({method})]");
        let body = |source: &str| source.split_once(&marker).map(|(_, rest)| rest.split("#[method").next().unwrap().to_owned());
        let on_main = body(main).unwrap_or_else(|| panic!("main view: {method}"));
        assert!(on_main.contains("ime_traits.get().raw"), "main view: {method} must follow `raw`");
        let on_proxy = body(proxy).unwrap_or_else(|| panic!("sign-in field: {method}"));
        assert!(on_proxy.contains("No") && !on_proxy.contains("Default"), "sign-in field: {method}");
    }
}
