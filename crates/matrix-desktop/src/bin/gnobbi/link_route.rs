//! Which signed-in account a `matrix:`/matrix.to room link opens in (pure: no SDK, no network).

/// A room as the account lists it: room id and its aliases (canonical first, then alternatives).
pub type RoomKey<'a> = (&'a str, &'a [String]);

#[derive(Debug, PartialEq, Eq)]
pub enum Route {
    Shown,
    /// Index into the `others` given to `pick`.
    Other(usize),
    None,
}

fn holds<'a>(rooms: impl IntoIterator<Item = RoomKey<'a>>, target: &str) -> bool {
    rooms.into_iter().any(|(id, aliases)| id == target || aliases.iter().any(|a| a == target))
}

/// The shown account wins, then the first of `others` (caller passes them in catalog order).
pub fn pick<'a, R: IntoIterator<Item = RoomKey<'a>>>(target: &str, shown: R, others: impl IntoIterator<Item = R>) -> Route {
    if holds(shown, target) {
        return Route::Shown;
    }
    others.into_iter().position(|r| holds(r, target)).map_or(Route::None, Route::Other)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn al(a: &[&str]) -> Vec<String> { a.iter().map(|s| s.to_string()).collect() }

    #[test]
    fn shown_other_both_none() {
        let (none, main) = (al(&[]), al(&["#m:s.org", "#alt:s.org"]));
        let shown = vec![("!a:s.org", none.as_slice())];
        let other = vec![("!b:s.org", main.as_slice())];
        let others = || vec![vec![("!z:s.org", none.as_slice())], other.clone()];
        assert_eq!(pick("!a:s.org", shown.clone(), others()), Route::Shown);
        assert_eq!(pick("!b:s.org", shown.clone(), others()), Route::Other(1));
        assert_eq!(pick("#m:s.org", shown.clone(), others()), Route::Other(1), "canonical alias");
        assert_eq!(pick("#alt:s.org", shown.clone(), others()), Route::Other(1), "alt alias");
        assert_eq!(pick("!nope:s.org", shown.clone(), others()), Route::None);
        // in several accounts: shown first, then catalog order
        let both = vec![("!b:s.org", main.as_slice())];
        assert_eq!(pick("!b:s.org", both.clone(), others()), Route::Shown);
        assert_eq!(pick("!b:s.org", shown, vec![other.clone(), other, both]), Route::Other(0));
    }
}
