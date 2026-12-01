//! The SDK `Timeline` reports its changes as `VectorDiff`s. A mirror applies them to the rows already converted for the UI,
//! so a page that adds 25 items converts 25 items, not the whole room again.
use eyeball_im::VectorDiff;

/// Applies `diffs` to `rows` (one entry per SDK item, same order) and returns how many items were converted.
/// `Reset` and `Clear` are the only diffs that touch everything; the SDK sends them on a gap in sync, not while paging back.
pub fn apply_diffs<T: Clone, R>(rows: &mut Vec<R>, diffs: impl IntoIterator<Item = VectorDiff<T>>, mut convert: impl FnMut(&T) -> R) -> usize {
    let mut converted = 0;
    let mut one = |v: &T| {
        converted += 1;
        convert(v)
    };
    for diff in diffs {
        match diff {
            VectorDiff::Append { values } => rows.extend(values.iter().map(&mut one)),
            VectorDiff::Clear => rows.clear(),
            VectorDiff::PushFront { value } => rows.insert(0, one(&value)),
            VectorDiff::PushBack { value } => rows.push(one(&value)),
            VectorDiff::PopFront => {
                rows.remove(0);
            }
            VectorDiff::PopBack => {
                rows.pop();
            }
            VectorDiff::Insert { index, value } => rows.insert(index, one(&value)),
            VectorDiff::Set { index, value } => rows[index] = one(&value),
            VectorDiff::Remove { index } => {
                rows.remove(index);
            }
            VectorDiff::Truncate { length } => rows.truncate(length),
            VectorDiff::Reset { values } => *rows = values.iter().map(&mut one).collect(),
        }
    }
    converted
}

#[cfg(test)]
mod tests {
    use super::*;
    use VectorDiff::*;

    fn v(values: impl IntoIterator<Item = u32>) -> eyeball_im::Vector<u32> {
        values.into_iter().collect()
    }

    #[test]
    fn incremental_diffs_convert_only_what_changed_and_a_reset_converts_everything() {
        let mut rows: Vec<u32> = (0..1000).collect();
        let push: Vec<VectorDiff<u32>> = (0..25).map(|i| PushFront { value: 2000 + i }).collect();
        assert_eq!(apply_diffs(&mut rows, push, |v| *v), 25, "25 PushFront on 1000 rows = 25 conversions");
        assert_eq!(rows.len(), 1025);
        assert_eq!(rows[0], 2024, "the last pushed is the first");
        assert_eq!(apply_diffs(&mut rows, vec![Insert { index: 3, value: 7 }], |v| *v), 1);
        assert_eq!(rows[3], 7);
        assert_eq!(apply_diffs(&mut rows, vec![Set { index: 0, value: 9 }], |v| *v), 1, "late decryption = Set, one conversion");
        assert_eq!(rows[0], 9);
        assert_eq!(apply_diffs(&mut rows, vec![Reset { values: (0..1000).collect() }], |v| *v), 1000);
        assert_eq!(rows.len(), 1000);
    }

    #[test]
    fn removals_and_the_other_diffs_keep_the_rows_aligned_without_converting() {
        let mut rows = vec![0u32, 1, 2, 3, 4, 5];
        let mut calls = 0;
        let n = apply_diffs(&mut rows, vec![PopFront, PopBack, Remove { index: 1 }, Truncate { length: 2 }], |v: &u32| {
            calls += 1;
            *v
        });
        assert_eq!((n, calls, rows.clone()), (0, 0, vec![1, 3]));
        assert_eq!(apply_diffs(&mut rows, vec![Append { values: v([8, 9]) }, PushBack { value: 10 }], |v| *v), 3);
        assert_eq!(rows, vec![1, 3, 8, 9, 10]);
        assert_eq!(apply_diffs(&mut rows, vec![Clear], |v: &u32| *v), 0);
        assert!(rows.is_empty());
    }
}
