//! Launcher order is independent of taskbar pins. Each app belongs to one slot.
use super::Window;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Library(pub Vec<Slot>);
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Slot {
    App(String),
    Folder { name: String, apps: Vec<String> },
}
impl Library {
    pub fn sync(&mut self, installed: &[&str]) {
        let mut available = installed.iter().copied().collect::<HashSet<_>>();
        self.0.retain_mut(|slot| match slot {
            Slot::App(id) => available.remove(id.as_str()),
            Slot::Folder { apps, .. } => {
                apps.retain(|id| available.remove(id.as_str()));
                !apps.is_empty()
            }
        });
        for &id in installed {
            if available.remove(id) {
                self.0.push(Slot::App(id.into()))
            }
        }
    }

    pub fn move_item(
        &mut self,
        folder: Option<usize>,
        from: usize,
        to: usize,
        merge: bool,
        after: bool,
    ) {
        if from == to {
            return;
        }
        if let Some(i) = folder {
            if let Some(Slot::Folder { apps, .. }) = self.0.get_mut(i)
                && from < apps.len()
                && to < apps.len()
            {
                let id = apps.remove(from);
                apps.insert(to + after as usize - (from < to) as usize, id);
            }
            return;
        }
        if from >= self.0.len() || to >= self.0.len() {
            return;
        }
        let item = self.0.remove(from);
        let target = to - (from < to) as usize;
        if merge && let Slot::App(id) = item {
            let slot = &mut self.0[target];
            match slot {
                Slot::App(other) => {
                    *slot = Slot::Folder {
                        name: crate::tr("Folder"),
                        apps: vec![other.clone(), id],
                    }
                }
                Slot::Folder { apps, .. } => apps.push(id),
            }
        } else {
            self.0.insert(target + after as usize, item)
        }
    }
    pub fn extract(&mut self, i: usize, child: Option<usize>) {
        let Some(Slot::Folder { apps, .. }) = self.0.get_mut(i) else {
            return;
        };
        if let Some(index) = child
            && index >= apps.len()
        {
            return;
        }
        let out = if let Some(index) = child {
            vec![apps.remove(index)]
        } else {
            std::mem::take(apps)
        };
        let end = i + 1;
        let start = if apps.is_empty() { i } else { end };
        self.0.splice(start..end, out.into_iter().map(Slot::App));
    }
}

// The workspace strip includes inactive windows. Keep the full rebuild for
// changes to membership, ordering, application icons or any frame rectangle.
pub fn same_layout(before: &[Vec<Window>], after: &[Vec<Window>]) -> bool {
    before.len() == after.len()
        && before.iter().zip(after).all(|(a, b)| {
            a.len() == b.len()
                && a.iter().zip(b).all(|(x, y)| {
                    (x.0, &x.2, x.3, x.4, x.5, x.6) == (y.0, &y.2, y.3, y.4, y.5, y.6)
                })
        })
}

// Evaluate row breaks with a common scale. This preserves relative window sizes
// and keeps spatial neighbors close without iterative collision simulations.
pub fn spread(windows: &[Window], width: i32, height: i32) -> Vec<(usize, i32, i32, i32, i32)> {
    let n = windows.len();
    if n == 0 {
        return Vec::new();
    }
    let mut order = (0..n).collect::<Vec<_>>();
    order.sort_by_key(|&i| {
        let a = &windows[i];
        (a.4 + a.6 / 2, a.3, a.0)
    });
    let mut best = (0., 1usize, 0);
    for cols in 1..=n {
        let rows = n.div_ceil(cols) as i32;
        let gap = if rows > 5 || cols > 7 { 16 } else { 46 };
        let mut total = 0;
        let mut zoom = 1f64;
        for row in order.chunks(cols) {
            let span = row.iter().map(|&i| windows[i].5.max(1)).sum::<i32>();
            total += row.iter().map(|&i| windows[i].6.max(1)).max().unwrap();
            zoom = zoom.min((width - 28 * (row.len() as i32 - 1)) as f64 / span as f64);
        }
        zoom = zoom.min((height - gap * rows) as f64 / total as f64);
        if zoom > best.0 {
            best = (zoom, cols, gap)
        }
    }
    let (zoom, cols, gap) = best;
    let size = |i: usize| {
        (
            (windows[i].5 as f64 * zoom).round().max(1.) as i32,
            (windows[i].6 as f64 * zoom).round().max(1.) as i32,
        )
    };
    let row_height = |row: &[usize]| row.iter().map(|&i| size(i).1).max().unwrap() + gap;
    let mut y = (height - order.chunks(cols).map(row_height).sum::<i32>()) / 2;
    let mut out = Vec::with_capacity(n);
    for row in order.chunks_mut(cols) {
        row.sort_by_key(|&i| {
            let a = &windows[i];
            (a.3 + a.5 / 2, a.0)
        });
        let rh = row_height(row);
        let span = row.iter().map(|&i| size(i).0 + 28).sum::<i32>() - 28;
        let mut x = (width - span) / 2;
        for &i in row.iter() {
            let (w, h) = size(i);
            out.push((i, x, y + (rh - gap - h) / 2, w, h));
            x += w + 28;
        }
        y += rh;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_titles_can_change_in_place() {
        let win: Window = (1, "A".into(), "editor".into(), 5, 6, 90, 60);
        let before = vec![vec![win], vec![]];
        let mut after = before.clone();
        after[0][0].1 = "B".into();
        assert!(same_layout(&before, &after));
        after[0][0].5 += 1;
        assert!(!same_layout(&before, &after));
        after[0][0].5 -= 1;
        after[0][0].0 += 1;
        assert!(!same_layout(&before, &after));
        after[0][0].0 -= 1;
        after[0][0].2 = "reader".into();
        assert!(!same_layout(&before, &after));
        assert!(!same_layout(&before, &before[..1]));
        after[0].clear();
        assert!(!same_layout(&before, &after));
    }
    #[test]
    fn folders_preserve_order() {
        let mut l = Library::default();
        l.sync(&["a", "b", "c"]);
        l.move_item(None, 2, 0, true, false);
        l.move_item(Some(0), 0, 1, false, true);
        l.extract(0, None);
        assert_eq!(l.0, ["c", "a", "b"].map(|s| Slot::App(s.into())));
        l.move_item(None, 0, 2, true, false);
        l.sync(&["a", "d", "d"]);
        l.extract(0, None);
        assert_eq!(l.0, [Slot::App("a".into()), Slot::App("d".into())]);
    }
    #[test]
    fn spread_preserves_shape_and_position() {
        let mut wins = vec![(1, String::new(), String::new(), 40, 80, 540, 360)];
        assert_eq!(spread(&wins, 1200, 700)[0], (0, 330, 147, 540, 360));
        wins.push((2, String::new(), String::new(), 30, 100, 280, 500));
        let out = spread(&wins, 1200, 700);
        assert_eq!(out[0].0, 1);
        assert!(out[0].1 + out[0].3 < out[1].1);
    }
}
