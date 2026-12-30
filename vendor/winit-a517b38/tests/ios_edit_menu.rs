//! The edit menu and the magnifier are asked for by the app, which knows where the cursor and the selection are: the
//! view opens neither from a gesture of its own. UIKit can't run on the host, so this checks what the view registers.

#[test]
fn no_gesture_of_the_view_opens_the_edit_menu() {
    let view = include_str!("../src/platform_impl/ios/view.rs");
    let install = view.split("fn install_edit_menu").nth(1).unwrap().split("fn present_edit_menu").next().unwrap();
    assert!(!install.contains("GestureRecognizer"), "a gesture opens the edit menu without the app");
}
