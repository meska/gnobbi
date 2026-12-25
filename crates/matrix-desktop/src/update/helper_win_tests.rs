//! Real Win32 codes: a second process holds the file while the production calls run.
use super::{super::install, win};
use std::{
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::Duration,
};

fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("gnobbi-win-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// PowerShell opens `p` sharing reads only, says so, and keeps it for `ms`.
fn hold(p: &Path, ms: u64) -> Child {
    let script = format!("$f=[IO.File]::Open('{}','Open','Read','Read'); 'held'; [Console]::Out.Flush(); Start-Sleep -Milliseconds {ms}; $f.Close()", p.display());
    let mut c = Command::new("powershell").args(["-NoProfile", "-Command", &script]).stdout(Stdio::piped()).spawn().unwrap();
    let mut line = String::new();
    BufReader::new(c.stdout.take().unwrap()).read_line(&mut line).unwrap();
    assert_eq!(line.trim(), "held");
    c
}

fn pair(name: &str) -> (PathBuf, PathBuf) {
    let d = dir(name);
    let (new, target) = (d.join(".gnobbi.9.1.0.new"), d.join("gnobbi.exe"));
    std::fs::write(&new, b"new").unwrap();
    std::fs::write(&target, b"old").unwrap();
    (new, target)
}

#[test]
fn a_held_file_fails_once_and_succeeds_with_the_retry() {
    for held_target in [false, true] {
        let (new, target) = pair(&format!("brief-{held_target}"));
        let mut c = hold(if held_target { &target } else { &new }, 1500);
        let single = win::move_replace(&new, &target).unwrap_err();
        println!("held_target={held_target}: single move -> {single}");
        assert!(install::BUSY.contains(&single.raw_os_error().unwrap()));
        install::retry_busy(install::BUSY, &std::thread::sleep, || win::move_replace(&new, &target)).unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"new");
        c.wait().unwrap();
    }
}

#[test]
fn a_file_held_for_good_leaves_the_target_and_names_it() {
    let (new, target) = pair("forever");
    let mut c = hold(&new, 60_000);
    let t = std::time::Instant::now();
    let e = install::retry_busy(install::BUSY, &std::thread::sleep, || win::move_replace(&new, &target)).unwrap_err();
    let line = install::busy_message(&e, &new, install::BUSY);
    println!("after {:?}: {line}", t.elapsed());
    assert!(t.elapsed() < Duration::from_secs(20));
    assert_eq!(line.lines().count(), 1);
    assert!(line.contains(".gnobbi.9.1.0.new") && !line.contains(&*std::env::temp_dir().to_string_lossy()));
    assert_eq!(std::fs::read(&target).unwrap(), b"old");
    c.kill().unwrap();
    c.wait().unwrap();
}

#[test]
fn a_write_open_on_a_held_file_is_the_reported_32() {
    let (new, _) = pair("flush");
    let flush = || std::fs::OpenOptions::new().write(true).open(&new).and_then(|f| f.sync_all());
    let mut c = hold(&new, 1500);
    let single = flush().unwrap_err();
    println!("single flush -> {single}");
    assert_eq!(single.raw_os_error(), Some(32));
    install::retry_busy(install::BUSY, &std::thread::sleep, flush).unwrap();
    c.wait().unwrap();
}

#[test]
fn a_missing_parent_pid_is_refused() {
    // Not a multiple of four: never a live pid.
    assert!(win::Parent::open(0x7FFF_FFF1).is_err());
}

#[test]
fn a_parent_that_stays_times_out_and_one_that_left_does_not() {
    let me = win::Parent::open(std::process::id()).unwrap();
    assert!(me.wait(100).is_err());
    let mut c = Command::new("cmd").args(["/C", "exit"]).spawn().unwrap();
    let gone = win::Parent::open(c.id()).unwrap();
    c.wait().unwrap();
    gone.wait(100).unwrap();
}

#[test]
#[ignore = "known gap: a folder without write permission is reported as a file in use"]
fn a_denied_folder_is_not_reported_as_a_file_in_use() {
    let d = dir("denied");
    let user = std::env::var("USERNAME").unwrap();
    let acl = |args: &[&str]| assert!(Command::new("icacls").arg(&d).args(args).status().unwrap().success());
    acl(&["/deny", &format!("{user}:(WD)")]);
    let e = std::fs::OpenOptions::new().write(true).create_new(true).open(d.join(".gnobbi-helper-1-1.exe")).unwrap_err();
    acl(&["/remove:d", &user]);
    // What `win::start` does with that error.
    let line = install::busy_message(&e, &d.join(".gnobbi-helper-1-1.exe"), install::BUSY);
    println!("{e} -> {line}");
    assert_eq!(line, install::message(&e));
}
