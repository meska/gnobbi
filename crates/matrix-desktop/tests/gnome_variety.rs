//! Variety of the gnome avatars, plus the 8×8 preview grids (`GNOME_GRID_DIR=out cargo test --test gnome_variety -- --ignored grid`).
use matrix_desktop::gnome::{gnome_svg, render_gnome};
use std::collections::HashSet;

/// Vocabulary of drawn shapes: every distinct `d="…"` path any of `n` seeds uses (hats, beards, hair, eyes, mouths...).
/// Colours alone make every seed unique, so counting distinct SVGs would say nothing; a new shape raises this number.
fn shapes(female: bool, n: usize) -> usize {
    let mut set = HashSet::new();
    for i in 0..n {
        for p in gnome_svg(&format!("variety-{i}"), female).split(" d=\"").skip(1) {
            set.insert(p.split('"').next().unwrap().to_string());
        }
    }
    set.len()
}

#[test]
fn gnomes_use_a_wide_vocabulary_of_shapes() {
    let (m, f) = (shapes(false, 1000), shapes(true, 1000));
    println!("distinct paths in 1000 seeds: male {m}, female {f}");
    assert!(m >= MIN_SHAPES_MALE && f >= MIN_SHAPES_FEMALE, "male {m}, female {f}");
}

const MIN_SHAPES_MALE: usize = 53;
const MIN_SHAPES_FEMALE: usize = 43;

#[test]
fn distinct_seeds_produce_distinct_avatars() {
    for female in [false, true] {
        let avatars: HashSet<_> = (0..1000)
            .map(|i| gnome_svg(&format!("variety-{i}"), female))
            .collect();
        println!("female={female}: {} distinct SVGs", avatars.len());
        assert!(avatars.len() >= 950);
    }
}

#[test]
fn same_seed_same_svg() {
    for female in [false, true] {
        for i in 0..200 {
            let s = format!("det-{i}");
            assert_eq!(gnome_svg(&s, female), gnome_svg(&s, female), "{s}");
        }
    }
}

#[test]
#[ignore = "writes preview PNGs, run by hand"]
fn grid() {
    let dir = std::path::PathBuf::from(std::env::var("GNOME_GRID_DIR").expect("set GNOME_GRID_DIR"));
    std::fs::create_dir_all(&dir).unwrap();
    const T: u32 = 128;
    for (female, name) in [(false, "gnomi"), (true, "gnome")] {
        let mut g = image::RgbaImage::new(8 * T, 8 * T);
        for i in 0..64u32 {
            let t = render_gnome(&format!("grid-{i}"), female, T).unwrap();
            image::imageops::replace(&mut g, &t, ((i % 8) * T) as i64, ((i / 8) * T) as i64);
        }
        g.save(dir.join(format!("{name}-8x8.png"))).unwrap();
    }
}
