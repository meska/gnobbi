//! A point on Earth and its RFC 5870 `geo:` URI (the `geo_uri` of `m.location`), SDK- and UI-independent.
//! Shared by sending (phone, desktop dialog) and receiving: nobody else builds or parses the URI.

/// WGS-84 latitude and longitude in degrees; `accuracy` is the uncertainty radius in metres (`;u=`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fix {
    pub lat: f64,
    pub lon: f64,
    pub accuracy: Option<f64>,
}

impl Fix {
    /// None for NaN/infinite values, a latitude outside ±90, a longitude outside ±180 or a negative accuracy.
    pub fn new(lat: f64, lon: f64, accuracy: Option<f64>) -> Option<Self> {
        let ok = lat.is_finite() && lon.is_finite() && lat.abs() <= 90. && lon.abs() <= 180. && accuracy.is_none_or(|a| a.is_finite() && a >= 0.);
        ok.then_some(Self { lat, lon, accuracy })
    }

    /// `geo:lat,lon` with six decimals (about 0.1 m) and, when known, `;u=` the accuracy rounded up to whole metres.
    pub fn geo_uri(&self) -> String {
        let mut uri = format!("geo:{},{}", degrees(self.lat), degrees(self.lon));
        if let Some(u) = self.accuracy {
            uri.push_str(&format!(";u={}", u.ceil()));
        }
        uri
    }

    /// The point on openstreetmap.org (`mlat`/`mlon` marker, view centred on it): what a tap on a received location opens.
    pub fn osm_url(&self) -> String {
        let (lat, lon) = (degrees(self.lat), degrees(self.lon));
        format!("https://www.openstreetmap.org/?mlat={lat}&mlon={lon}#map=16/{lat}/{lon}")
    }

    /// The plain-text fallback of the message: language-neutral, readable by clients that ignore `m.location`.
    pub fn body(&self) -> String {
        format!("{}, {}", degrees(self.lat), degrees(self.lon))
    }

    /// The point of a `geo:` URI: `lat,lon[,alt][;crs=wgs84][;u=n]`, scheme in any case. The altitude is dropped; another
    /// `crs` or any malformed or out-of-range number gives None.
    pub fn parse(uri: &str) -> Option<Self> {
        let (scheme, rest) = uri.trim().split_once(':')?;
        if !scheme.eq_ignore_ascii_case("geo") {
            return None;
        }
        let mut parts = rest.split(';');
        let mut coords = parts.next()?.split(',');
        let (lat, lon) = (number(coords.next()?)?, number(coords.next()?)?);
        if let Some(alt) = coords.next() {
            number(alt)?;
        }
        if coords.next().is_some() {
            return None;
        }
        let mut accuracy = None;
        for param in parts {
            let (name, value) = param.split_once('=').unwrap_or((param, ""));
            match name.to_ascii_lowercase().as_str() {
                "crs" if !value.eq_ignore_ascii_case("wgs84") => return None,
                "u" => accuracy = Some(number(value)?),
                _ => {}
            }
        }
        Self::new(lat, lon, accuracy)
    }
}

/// Six decimals, and never a «-0.000000».
fn degrees(v: f64) -> String {
    let s = format!("{v:.6}");
    if s.starts_with('-') && s[1..].bytes().all(|b| b == b'0' || b == b'.') { s[1..].to_owned() } else { s }
}

/// RFC 5870 numbers are plain signed decimals: no exponent, no spaces, no `inf`/`NaN`.
fn number(s: &str) -> Option<f64> {
    let digits = s.strip_prefix(['-', '+']).unwrap_or(s);
    let plain = !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit() || b == b'.');
    plain.then(|| s.parse().ok()).flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fix(lat: f64, lon: f64, u: Option<f64>) -> Fix {
        Fix::new(lat, lon, u).unwrap()
    }

    #[test]
    fn uri_has_six_decimals_and_a_rounded_up_accuracy() {
        assert_eq!(fix(45.4642, 9.19, Some(4.2)).geo_uri(), "geo:45.464200,9.190000;u=5");
        assert_eq!(fix(-33.8688, -151.2093, None).geo_uri(), "geo:-33.868800,-151.209300");
        assert_eq!(fix(0., 0., Some(0.)).geo_uri(), "geo:0.000000,0.000000;u=0");
    }

    #[test]
    fn a_tiny_negative_value_does_not_print_a_negative_zero() {
        assert_eq!(fix(-0.0000001, 0., None).geo_uri(), "geo:0.000000,0.000000");
        assert_eq!(fix(-0.0000001, 0., None).body(), "0.000000, 0.000000");
    }

    #[test]
    fn osm_url_marks_the_point() {
        assert_eq!(fix(45.4642, -9.19, None).osm_url(), "https://www.openstreetmap.org/?mlat=45.464200&mlon=-9.190000#map=16/45.464200/-9.190000");
    }

    #[test]
    fn body_is_the_plain_pair() {
        assert_eq!(fix(45.4642, 9.19, Some(10.)).body(), "45.464200, 9.190000");
    }

    #[test]
    fn parse_round_trips_what_geo_uri_builds() {
        for f in [fix(45.464203, 9.189982, Some(12.)), fix(-90., 180., None), fix(0., -180., Some(0.))] {
            assert_eq!(Fix::parse(&f.geo_uri()), Some(f));
        }
    }

    #[test]
    fn parse_takes_the_forms_other_clients_send() {
        assert_eq!(Fix::parse("GEO:45.5,9.25,120;crs=WGS84;u=3.5"), Some(fix(45.5, 9.25, Some(3.5))));
        assert_eq!(Fix::parse(" geo:-1,+2 "), Some(fix(-1., 2., None)));
        assert_eq!(Fix::parse("geo:1,2;foo=bar;u=7"), Some(fix(1., 2., Some(7.))));
    }

    #[test]
    fn parse_refuses_what_is_not_a_point() {
        for bad in [
            "", "geo:", "geo:1", "geo:1,", "geo:a,b", "geo:91,0", "geo:0,181", "geo:-90.1,0", "geo:1,2,3,4", "geo:1,2;crs=epsg:3857",
            "geo:1,2;u=-1", "geo:1,2;u=x", "geo:NaN,0", "geo:inf,0", "geo:1e1,2", "geo:1 ,2", "https://x/1,2", "geo:1,2,x",
        ] {
            assert_eq!(Fix::parse(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn new_refuses_non_finite_out_of_range_and_negative_accuracy() {
        assert!(Fix::new(f64::NAN, 0., None).is_none());
        assert!(Fix::new(0., f64::INFINITY, None).is_none());
        assert!(Fix::new(90.0001, 0., None).is_none());
        assert!(Fix::new(0., 0., Some(-1.)).is_none());
        assert!(Fix::new(0., 0., Some(f64::NAN)).is_none());
        assert!(Fix::new(90., -180., Some(0.)).is_some());
    }
}
