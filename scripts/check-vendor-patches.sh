#!/bin/sh
# Proves that upstream at the pinned revision plus vendor/<name>.patches/ (in order) is vendor/<name>.
# Needs git and network. GNOBBI-VENDOR.md (our notes) is the only file not rebuilt.
set -eu
root=$(cd "$(dirname "$0")/.." && pwd)
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
# The egui repository uses LFS for images we do not vendor: keep git-lfs out of the way.
g() { git -c core.autocrlf=false -c filter.lfs.process= -c filter.lfs.smudge=cat -c filter.lfs.required=false "$@"; }

check() { # name repository revision paths-to-keep...
    name=$1 repo=$2 rev=$3
    shift 3
    g init -q "$tmp/$name.git"
    g -C "$tmp/$name.git" fetch -q --depth 1 "https://github.com/storytold/$repo" "$rev"
    mkdir "$tmp/$name"
    g -C "$tmp/$name.git" archive FETCH_HEAD "$@" | tar x -C "$tmp/$name"
    g init -q "$tmp/$name" # so that `git apply` cannot pick up an enclosing repository
    for p in "$root/vendor/$name.patches"/*.patch; do
        g -C "$tmp/$name" apply --whitespace=nowarn "$p"
    done
    rm -rf "$tmp/$name/.git" "$tmp/$name/docs"
    diff -r -x GNOBBI-VENDOR.md "$tmp/$name" "$root/vendor/$name"
    echo "ok: $name"
}

c=crates
check egui-6d518fc egui 6d518fc799681571963842f95b55a6b68431b15a \
    Cargo.toml LICENSE-APACHE LICENSE-MIT $c/ecolor $c/emath $c/epaint $c/epaint_default_fonts \
    $c/egui $c/egui-winit $c/egui-wgpu $c/egui_glow $c/eframe $c/egui_system_font_provider
check winit-a517b38 winit a517b3846ee8457d84ee4975110bfda6797c44dc .
