//! One page of a list whose records stand under each other, such as pages and categories.

use std::collections::HashMap;
use std::hash::Hash;

use crate::resource::{ListQuery, Listing, Row};

/// The most rows shown again above a page that begins inside a branch. A record that stands deeper has the nearest.
pub(crate) const MOST_ABOVE: usize = 20;

/// One page of a list whose records stand under each other: each after the one it is under, with those above the first of
/// them shown again, as WordPress shows its pages and its categories.
///
/// It is made of the keys alone, so a list reads the rest of a record for the one page it shows:
///
/// ```ignore
/// // Every page's key and the one it is under, as siblings are to stand.
/// let records: Vec<(i64, Option<i64>)> = /* … */;
/// let page = TreePage::of(records, query);
/// let read = /* the records whose key is in `page.ids()`, by their keys */;
///
/// Ok(page.listing(|id| read.get(&id).map(|it| Row::new(id).cell("title", &it.title))))
/// ```
///
/// It reads every record's key, so it is for a list that isn't too long for that. Where people search or choose another
/// order there is no tree: answer with a plain [`Listing`].
#[derive(Debug, Clone)]
pub struct TreePage<K> {
    places: Vec<Place<K>>,
    total: u64,
}

/// Where a record stands on the page.
#[derive(Debug, Clone, Copy)]
struct Place<K> {
    id: K,
    parent: Option<K>,
    /// It is a row of an earlier page.
    again: bool,
}

impl<K: Copy + Eq + Hash> TreePage<K> {
    /// The page that `query` asks for of `records`: each one's key and the key of the one it is under, with siblings in the
    /// order they are to stand in.
    ///
    /// One whose parent isn't among them is at the top, so whoever may not be shown a record is told nothing of it: leave it
    /// out. Records above each other in a ring, as only something else than the forms can store them, are there once each.
    ///
    /// For a grid and for a picker the records are in the same order, on no level and none twice.
    pub fn of(records: impl IntoIterator<Item = (K, Option<K>)>, query: &ListQuery) -> Self {
        let records: Vec<(K, Option<K>)> = records.into_iter().collect();
        let places: HashMap<K, usize> = records.iter().enumerate().map(|(at, (id, _))| (*id, at)).collect();
        let mut parents: Vec<Option<usize>> = records
            .iter()
            .map(|(_, parent)| parent.and_then(|parent| places.get(&parent).copied()))
            .collect();
        let order = in_order(&mut parents);

        let from = usize::try_from(query.offset()).unwrap_or(usize::MAX).min(order.len());
        let rows = usize::try_from(query.per_page).unwrap_or(usize::MAX);
        let shown = &order[from..from.saturating_add(rows).min(order.len())];
        let mut above: Vec<usize> = Vec::new();
        let mut at = shown.first().and_then(|first| parents[*first]);
        while let Some(parent) = at.filter(|_| !query.grid && above.len() < MOST_ABOVE) {
            above.push(parent);
            at = parents[parent];
        }

        let place = |at: usize, again: bool| Place {
            id: records[at].0,
            parent: parents[at].filter(|_| !query.grid).map(|parent| records[parent].0),
            again,
        };
        let above = above.into_iter().rev().map(|at| place(at, true));

        Self {
            places: above.chain(shown.iter().map(|at| place(*at, false))).collect(),
            total: records.len() as u64,
        }
    }

    /// The keys of the records on the page, those shown again among them.
    #[must_use]
    pub fn ids(&self) -> Vec<K> {
        self.places.iter().map(|place| place.id).collect()
    }

    /// The page, each row at its level: `row` makes the row of the record with a key. Answer `None` for one that is gone
    /// since the keys were read. What is under it then stands at the top, for no row may be taken for its parent.
    pub fn listing(self, mut row: impl FnMut(K) -> Option<Row>) -> Listing {
        let mut levels: HashMap<K, usize> = HashMap::with_capacity(self.places.len());
        let rows = self
            .places
            .into_iter()
            .filter_map(|place| {
                let row = row(place.id)?;
                let level = place
                    .parent
                    .and_then(|parent| levels.get(&parent))
                    .map_or(0, |level| level + 1);
                levels.insert(place.id, level);
                let row = row.level(level);

                Some(if place.again { row.shown_again() } else { row })
            })
            .collect();

        Listing {
            rows,
            total: self.total,
        }
    }
}

/// The places of the records, each after its parent's, siblings as they came. A ring has no top: the first of it that
/// came is made one, and has no parent any more.
fn in_order(parents: &mut [Option<usize>]) -> Vec<usize> {
    let mut under: Vec<Vec<usize>> = vec![Vec::new(); parents.len()];
    for (at, parent) in parents.iter().enumerate() {
        if let Some(parent) = parent {
            under[*parent].push(at);
        }
    }
    let mut order = Vec::with_capacity(parents.len());
    let mut is_placed = vec![false; parents.len()];
    let tops: Vec<usize> = (0..parents.len()).filter(|at| parents[*at].is_none()).collect();
    for top in tops.into_iter().chain(0..parents.len()) {
        if is_placed[top] {
            continue;
        }
        parents[top] = None;
        let mut waiting = vec![top];
        while let Some(at) = waiting.pop() {
            if std::mem::replace(&mut is_placed[at], true) {
                continue;
            }
            order.push(at);
            waiting.extend(under[at].iter().rev().filter(|child| !is_placed[**child]));
        }
    }

    order
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    fn query(page: u64, per_page: u64) -> ListQuery {
        ListQuery {
            search: None,
            sort: None,
            view: None,
            filters: BTreeMap::new(),
            page,
            per_page,
            grid: false,
        }
    }

    /// Each row as its key, a dash for each level before it, and brackets where it is shown again.
    fn shown(records: &[(u32, Option<u32>)], query: &ListQuery, gone: &[u32]) -> Vec<String> {
        let page = TreePage::of(records.iter().copied(), query);
        let ids = page.ids();
        let listing = page.listing(|id| (!gone.contains(&id)).then(|| Row::new(id)));
        assert_eq!(listing.total, records.len() as u64);
        assert_eq!(
            ids.len(),
            listing.rows.len() + gone.iter().filter(|id| ids.contains(id)).count()
        );

        listing
            .rows
            .iter()
            .map(|row| {
                let row = serde_json::to_value(row).unwrap();
                let dashes = "-".repeat(row["level"].as_u64().unwrap_or(0) as usize);
                let id = row["id"].as_str().unwrap();
                if row["again"] == true {
                    format!("({dashes}{id})")
                } else {
                    format!("{dashes}{id}")
                }
            })
            .collect()
    }

    /// 1 with 2 (with 3 and 4) and 5 under it, then 6 with 7.
    const TREE: [(u32, Option<u32>); 7] = [
        (6, None),
        (3, Some(2)),
        (1, None),
        (4, Some(2)),
        (2, Some(1)),
        (7, Some(6)),
        (5, Some(1)),
    ];

    #[test]
    fn each_record_stands_after_the_one_it_is_under() {
        assert_eq!(
            shown(&TREE, &query(1, 20), &[]),
            ["6", "-7", "1", "-2", "--3", "--4", "-5"]
        );
        assert_eq!(shown(&[], &query(1, 20), &[]), Vec::<String>::new());
    }

    #[test]
    fn a_page_that_begins_inside_a_branch_shows_those_above_again() {
        let pages = |per_page: u64| -> Vec<Vec<String>> {
            (1..=7_u64.div_ceil(per_page))
                .map(|page| shown(&TREE, &query(page, per_page), &[]))
                .collect()
        };
        assert_eq!(
            pages(3),
            [vec!["6", "-7", "1"], vec!["(1)", "-2", "--3", "--4"], vec!["(1)", "-5"]]
        );
        assert_eq!(pages(5)[1], ["(1)", "(-2)", "--4", "-5"]);
        // Every record is on one page as its own, whatever is shown again.
        for per_page in 1..=8 {
            let mut own: Vec<String> = pages(per_page).concat();
            own.retain(|row| !row.starts_with('('));
            assert_eq!(own, ["6", "-7", "1", "-2", "--3", "--4", "-5"], "{per_page}");
        }
        // Past the end there is nothing, and how many there are.
        assert_eq!(shown(&TREE, &query(9, 20), &[]), Vec::<String>::new());
        assert_eq!(shown(&TREE, &query(u64::MAX, 100), &[]), Vec::<String>::new());
    }

    #[test]
    fn a_record_whose_parent_is_not_shown_is_at_the_top() {
        assert_eq!(shown(&[(2, Some(1)), (3, Some(2))], &query(1, 20), &[]), ["2", "-3"]);
        // Gone since the keys were read: what was under it isn't under the row before.
        assert_eq!(shown(&TREE, &query(1, 20), &[2]), ["6", "-7", "1", "3", "4", "-5"]);
        assert_eq!(shown(&TREE, &query(2, 3), &[1]), ["2", "-3", "-4"]);
    }

    #[test]
    fn a_ring_and_a_deep_line_have_an_end() {
        // 1 and 2 above each other, 3 above itself, and 4 under the ring.
        let ring = [(4, Some(1)), (1, Some(2)), (2, Some(1)), (3, Some(3)), (5, None)];
        assert_eq!(shown(&ring, &query(1, 20), &[]), ["5", "4", "1", "-2", "3"]);

        let deep: Vec<(u32, Option<u32>)> = (0..50_000_u32).map(|id| (id, id.checked_sub(1))).collect();
        let last = shown(&deep, &query(2_500, 20), &[]);
        assert_eq!(last.len(), 20 + MOST_ABOVE);
        assert_eq!(last[0], "(49960)");
        assert_eq!(last[39], format!("{}49999", "-".repeat(39)));
    }

    #[test]
    fn a_grid_has_no_levels_and_nothing_twice() {
        let grid = ListQuery {
            grid: true,
            ..query(2, 3)
        };
        assert_eq!(shown(&TREE, &grid, &[]), ["2", "3", "4"]);
    }
}
