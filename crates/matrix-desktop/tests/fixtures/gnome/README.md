# Gnome avatar fixtures

SVG reference output of the Go `gnomeSVG(seed, female)` (gnobbi-avatargen, commit a014120).
Seeds are md5 of fictitious Matrix IDs (`@fixtureN:example.org`), some with a `-1`/`-2` counter. `index.tsv` maps seed -> files.

Regenerate (do not hand-edit): in the Go repo at a014120,
`cp gen_fixtures_test.go.txt <avatargen>/zz_fixtures_test.go && FIXDIR=<this dir> go test -run TestGenFixtures . && rm <avatargen>/zz_fixtures_test.go`
