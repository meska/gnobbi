//! UIKit passes nil positions and ranges to `UITextInput` (its tokenizer does after an autocorrected
//! word is deleted). A `&T` parameter can't hold nil, and debug builds abort messaging it. The iOS
//! view only builds for iOS, so this reads its source.

#[test]
fn uikit_positions_and_ranges_may_be_nil() {
    let source = include_str!("../src/platform_impl/ios/view.rs");
    let start = source.find("unsafe impl UITextInput for WinitView").expect("the UITextInput impl");
    let end = start + source[start..].find("\n    }\n").expect("the end of the impl");
    let bare: Vec<&str> = source[start..end]
        .lines()
        .filter(|line| line.contains(": &UITextPosition") || line.contains(": &UITextRange"))
        .map(str::trim)
        .collect();
    assert!(bare.is_empty(), "take Option<&..>, UIKit may pass nil: {bare:#?}");
}
