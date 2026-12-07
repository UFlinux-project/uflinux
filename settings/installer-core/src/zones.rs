use std::path::Path;
use std::sync::OnceLock;

#[derive(Clone)]
pub struct Zone {
    pub id: String,
    pub point: Option<(f64, f64)>,
}

pub fn valid(zone: &str) -> bool {
    if zone.is_empty()
        || zone.contains("..")
        || !zone.split('/').all(|segment| {
            !segment.is_empty()
                && segment
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"_+.-".contains(&c))
        })
    {
        return false;
    }
    let base = Path::new("/usr/share/zoneinfo");
    base.join(zone).canonicalize().is_ok_and(|path| {
        path.starts_with(base)
            && path.is_file()
            && std::fs::File::open(path).is_ok_and(|file| {
                use std::io::Read;
                let mut magic = [0; 4];
                (&file).read_exact(&mut magic).is_ok() && &magic == b"TZif"
            })
    })
}

fn coordinate(raw: &str, width: usize) -> Option<f64> {
    let sign = match raw.as_bytes().first()? {
        b'+' => 1.0,
        b'-' => -1.0,
        _ => return None,
    };
    let digits = raw.get(1..)?;
    if !matches!(digits.len(), n if n == width + 2 || n == width + 4)
        || !digits.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let degrees: f64 = digits[..width].parse().ok()?;
    let minutes: f64 = digits[width..width + 2].parse().ok()?;
    let seconds: f64 = digits.get(width + 2..).unwrap_or("").parse().unwrap_or(0.0);
    Some(sign * (degrees + minutes / 60.0 + seconds / 3600.0))
}

pub fn all() -> &'static [Zone] {
    static ZONES: OnceLock<Vec<Zone>> = OnceLock::new();
    ZONES.get_or_init(|| {
        let data = std::fs::read_to_string("/usr/share/zoneinfo/zone.tab")
            .or_else(|_| std::fs::read_to_string("/usr/share/zoneinfo/zone1970.tab"))
            .unwrap_or_default();
        let mut zones = vec![Zone {
            id: "UTC".into(),
            point: None,
        }];
        for line in data.lines().filter(|l| !l.starts_with('#')) {
            let mut columns = line.split('\t').skip(1);
            let Some(coords) = columns.next() else {
                continue;
            };
            let Some(id) = columns.next() else {
                continue;
            };
            let Some(split) = coords
                .bytes()
                .skip(1)
                .position(|ch| ch == b'+' || ch == b'-')
            else {
                continue;
            };
            let (lat, lon) = coords.split_at(split + 1);
            if let (Some(lat), Some(lon)) = (coordinate(lat, 2), coordinate(lon, 3)) {
                zones.push(Zone {
                    id: id.into(),
                    point: Some((lon, lat)),
                });
            }
        }
        zones.sort_unstable_by(|a, b| a.id.cmp(&b.id));
        zones
    })
}

pub fn search(query: &str) -> impl Iterator<Item = &'static Zone> + '_ {
    let query = query.trim().to_lowercase().replace(' ', "_");
    all()
        .iter()
        .filter(move |zone| query.is_empty() || zone.id.to_lowercase().contains(&query))
}

pub fn land() -> &'static [Vec<(f64, f64)>] {
    static LAND: OnceLock<Vec<Vec<(f64, f64)>>> = OnceLock::new();
    LAND.get_or_init(|| {
        include_str!("../data/land.txt")
            .lines()
            .map(|line| {
                line.split_whitespace()
                    .filter_map(|pair| {
                        let (lon, lat) = pair.split_once(',')?;
                        Some((lon.parse().ok()?, lat.parse().ok()?))
                    })
                    .collect()
            })
            .collect()
    })
}

pub fn nearest(lon: f64, lat: f64) -> Option<&'static Zone> {
    let score = |(x, y): (f64, f64)| {
        let y = y.to_radians();
        let lat = lat.to_radians();
        lat.sin() * y.sin() + lat.cos() * y.cos() * (x - lon).to_radians().cos()
    };
    all()
        .iter()
        .filter_map(|zone| Some((zone, score(zone.point?))))
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(zone, _)| zone)
}

pub fn local_time(id: &str) -> String {
    // No process-global timezone changes. Call from a worker or capture only on selection.
    std::process::Command::new("date")
        .env("TZ", id)
        .arg("+%H:%M %Z")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
        .unwrap_or_default()
}
