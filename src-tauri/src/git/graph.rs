//! Commit-graph lane layout. Input commits must be in topological order
//! (children before parents). Each row gets the column of its node and the
//! line segments to draw within that row, in lane units:
//! y: 0 = top of row, 1 = node centre, 2 = bottom of row.

use serde::Serialize;

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Seg {
    pub x1: u16,
    pub y1: u8,
    pub x2: u16,
    pub y2: u8,
    pub c: u16,
}

#[derive(Serialize, Clone, Debug, Default)]
pub struct GraphRow {
    pub col: u16,
    pub color: u16,
    pub segs: Vec<Seg>,
}

pub fn layout<'a>(commits: impl IntoIterator<Item = (&'a str, &'a [String])>) -> (Vec<GraphRow>, usize) {
    // lanes[i] = (commit hash expected next in this lane, colour id)
    let mut lanes: Vec<Option<(&str, u16)>> = Vec::new();
    let mut next_color: u16 = 0;
    let mut rows = Vec::new();
    let mut max_cols = 1usize;

    let alloc = |lanes: &mut Vec<Option<(&'a str, u16)>>, avoid: Option<usize>| -> usize {
        match lanes.iter().enumerate().position(|(i, l)| l.is_none() && Some(i) != avoid) {
            Some(i) => i,
            None => {
                lanes.push(None);
                lanes.len() - 1
            }
        }
    };

    for (hash, parents) in commits {
        let hits: Vec<usize> = lanes
            .iter()
            .enumerate()
            .filter_map(|(i, l)| matches!(l, Some((h, _)) if *h == hash).then_some(i))
            .collect();
        let (col, color) = match hits.first() {
            Some(&i) => (i, lanes[i].unwrap().1),
            None => {
                let i = alloc(&mut lanes, None);
                let c = next_color;
                next_color = next_color.wrapping_add(1);
                (i, c)
            }
        };
        let mut segs = Vec::new();
        for (i, l) in lanes.iter().enumerate() {
            if let Some((_, c)) = l {
                if hits.contains(&i) {
                    segs.push(Seg { x1: i as u16, y1: 0, x2: col as u16, y2: 1, c: *c });
                } else {
                    segs.push(Seg { x1: i as u16, y1: 0, x2: i as u16, y2: 2, c: *c });
                }
            }
        }
        for &i in &hits {
            lanes[i] = None;
        }

        for (pi, parent) in parents.iter().enumerate() {
            let parent = parent.as_str();
            let existing = lanes.iter().position(|l| matches!(l, Some((h, _)) if *h == parent));
            if let (Some(j), true) = (existing, pi == 0 && lanes[col].is_none()) {
                if j > col {
                    // Keep the first-parent line in this column: bend lane j into it.
                    let jc = lanes[j].unwrap().1;
                    if let Some(seg) = segs.iter_mut().find(|s| s.x1 == j as u16 && s.y1 == 0 && s.x2 == j as u16) {
                        *seg = Seg { x1: j as u16, y1: 0, x2: col as u16, y2: 2, c: jc };
                    }
                    lanes[j] = None;
                    lanes[col] = Some((parent, color));
                    segs.push(Seg { x1: col as u16, y1: 1, x2: col as u16, y2: 2, c: color });
                    continue;
                }
            }
            if let Some(j) = existing {
                let c = lanes[j].unwrap().1;
                segs.push(Seg { x1: col as u16, y1: 1, x2: j as u16, y2: 2, c });
                continue;
            }
            let (k, c) = if pi == 0 && lanes[col].is_none() {
                (col, color)
            } else {
                let k = alloc(&mut lanes, Some(col));
                let c = next_color;
                next_color = next_color.wrapping_add(1);
                (k, c)
            };
            lanes[k] = Some((parent, c));
            segs.push(Seg { x1: col as u16, y1: 1, x2: k as u16, y2: 2, c });
        }

        max_cols = max_cols.max(lanes.len()).max(col + 1);
        while matches!(lanes.last(), Some(None)) {
            lanes.pop();
        }
        rows.push(GraphRow { col: col as u16, color, segs });
    }
    (rows, max_cols)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(input: &[(&str, &[&str])]) -> Vec<GraphRow> {
        let owned: Vec<(String, Vec<String>)> =
            input.iter().map(|(h, p)| (h.to_string(), p.iter().map(|s| s.to_string()).collect())).collect();
        layout(owned.iter().map(|(h, p)| (h.as_str(), p.as_slice()))).0
    }

    #[test]
    fn linear_history_stays_in_one_lane() {
        let rows = run(&[("c", &["b"]), ("b", &["a"]), ("a", &[])]);
        assert!(rows.iter().all(|r| r.col == 0));
        assert_eq!(rows[2].segs, vec![Seg { x1: 0, y1: 0, x2: 0, y2: 1, c: 0 }]);
    }

    #[test]
    fn merge_opens_and_closes_a_lane() {
        // m merges f into main; f and b both come from a.
        let rows = run(&[("m", &["b", "f"]), ("f", &["a"]), ("b", &["a"]), ("a", &[])]);
        assert_eq!(rows[0].col, 0);
        assert_eq!(rows[1].col, 1);
        assert_eq!(rows[2].col, 0);
        assert_eq!(rows[3].col, 0);
        // The side lane bends back into the main lane above `a`.
        assert!(rows[2].segs.contains(&Seg { x1: 1, y1: 0, x2: 0, y2: 2, c: 1 }));
        assert_eq!(rows[3].segs.len(), 1);
    }
}
