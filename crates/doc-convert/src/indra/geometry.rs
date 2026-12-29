//! Boxes, matrices and the small statistics that several steps use.

/// A box in pixels, with `y` down.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Rect {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
}

impl Rect {
    pub fn width(&self) -> f32 {
        self.x1 - self.x0
    }

    pub fn height(&self) -> f32 {
        self.y1 - self.y0
    }

    pub fn centre_y(&self) -> f32 {
        (self.y0 + self.y1) / 2.0
    }

    pub fn union(self, other: Self) -> Self {
        Self {
            x0: self.x0.min(other.x0),
            y0: self.y0.min(other.y0),
            x1: self.x1.max(other.x1),
            y1: self.y1.max(other.y1),
        }
    }
}

/// The box around the chosen boxes. `ids` must not be empty.
pub(super) fn hull(boxes: &[Rect], ids: &[usize]) -> Rect {
    ids[1..]
        .iter()
        .fold(boxes[ids[0]], |all, &i| all.union(boxes[i]))
}

/// The median; 0 for no values.
pub(super) fn median(values: impl IntoIterator<Item = f32>) -> f32 {
    let mut values: Vec<f32> = values.into_iter().collect();
    values.sort_by(f32::total_cmp);
    let n = values.len();
    match n {
        0 => 0.0,
        _ if n % 2 == 1 => values[n / 2],
        _ => (values[n / 2 - 1] + values[n / 2]) / 2.0,
    }
}

pub(super) fn sigmoid(v: f32) -> f32 {
    1.0 / (1.0 + (-v).exp())
}

/// The position of the largest value, the first one if there are more.
pub(super) fn argmax(values: impl IntoIterator<Item = f32>) -> usize {
    values
        .into_iter()
        .enumerate()
        .fold((0, f32::NEG_INFINITY), |best, (i, v)| {
            if v > best.1 { (i, v) } else { best }
        })
        .0
}

/// A matrix, row by row.
#[derive(Clone)]
pub(super) struct Matrix {
    pub columns: usize,
    pub data: Vec<f32>,
}

impl Matrix {
    pub fn square(n: usize) -> Self {
        Self {
            columns: n,
            data: vec![0.0; n * n],
        }
    }

    pub fn at(&self, row: usize, column: usize) -> f32 {
        self.data[row * self.columns + column]
    }

    pub fn row(&self, row: usize) -> &[f32] {
        &self.data[row * self.columns..(row + 1) * self.columns]
    }

    pub fn rows(&self) -> usize {
        self.data.len().checked_div(self.columns).unwrap_or(0)
    }

    pub fn set(&mut self, row: usize, column: usize, value: f32) {
        self.data[row * self.columns + column] = value;
    }

    /// The rows and columns `ids`.
    pub fn select(&self, ids: &[usize]) -> Self {
        Self {
            columns: ids.len(),
            data: ids
                .iter()
                .flat_map(|&r| ids.iter().map(move |&c| self.at(r, c)))
                .collect(),
        }
    }
}

/// Group items by their pairwise "same group" logits: join the two groups with
/// the highest mean logit between them, while that mean is positive. One wrong
/// pair cannot join two groups that the other pairs keep apart.
pub(super) fn cluster(logits: &Matrix) -> Vec<Vec<usize>> {
    let n = logits.rows();
    let mut sums: Vec<f64> = logits.data.iter().map(|&v| f64::from(v)).collect();
    let mut means = sums.clone();
    for i in 0..n {
        sums[i * n + i] = 0.0;
        means[i * n + i] = f64::NEG_INFINITY;
    }
    let best_of = |row: &[f64]| {
        row.iter()
            .enumerate()
            .fold((0, f64::NEG_INFINITY), |best, (i, &v)| {
                if v > best.1 { (i, v) } else { best }
            })
    };
    let mut best: Vec<(usize, f64)> = means.chunks_exact(n.max(1)).map(best_of).collect();
    let mut members: Vec<Vec<usize>> = (0..n).map(|i| vec![i]).collect();
    for _ in 1..n {
        let (first, value) = best_of(&best.iter().map(|b| b.1).collect::<Vec<_>>());
        if value <= 0.0 {
            break;
        }
        let second = best[first].0;
        let (a, b) = (first.min(second), first.max(second));
        for k in 0..n {
            sums[a * n + k] += sums[b * n + k];
        }
        for k in 0..n {
            sums[k * n + a] += sums[k * n + b];
        }
        sums[a * n + a] = 0.0;
        let moved = std::mem::take(&mut members[b]);
        members[a].extend(moved);
        for k in 0..n {
            let mean = if k == a || members[k].is_empty() {
                f64::NEG_INFINITY
            } else {
                sums[a * n + k] / (members[a].len() * members[k].len()) as f64
            };
            means[a * n + k] = mean;
            means[k * n + a] = mean;
            means[b * n + k] = f64::NEG_INFINITY;
            means[k * n + b] = f64::NEG_INFINITY;
        }
        best[b] = (0, f64::NEG_INFINITY);
        for k in 0..n {
            if members[k].is_empty() {
                continue;
            }
            if k == a || best[k].0 == a || best[k].0 == b {
                best[k] = best_of(&means[k * n..(k + 1) * n]);
            } else if means[k * n + a] > best[k].1 {
                best[k] = (a, means[k * n + a]);
            }
        }
    }
    members.retain(|group| !group.is_empty());
    for group in &mut members {
        group.sort_unstable();
    }
    members
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_wrong_pair_does_not_join_two_groups() {
        // 0, 1 and 2, 3 belong together; the pair 1, 2 is wrong.
        let mut m = Matrix::square(4);
        for (a, b, v) in [
            (0, 1, 5.0),
            (2, 3, 5.0),
            (1, 2, 1.0),
            (0, 2, -5.0),
            (0, 3, -5.0),
            (1, 3, -5.0),
        ] {
            m.set(a, b, v);
            m.set(b, a, v);
        }
        assert_eq!(cluster(&m), [vec![0, 1], vec![2, 3]]);
        assert!(cluster(&Matrix::square(0)).is_empty());
    }

    #[test]
    fn median_of_an_even_count_is_the_middle() {
        assert_eq!(median([4.0, 1.0, 3.0, 2.0]), 2.5);
        assert_eq!(median([]), 0.0);
    }
}
