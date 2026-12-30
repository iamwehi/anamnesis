//! What was written knowing of what, and how conflicts end.
use crate::{Item, clash::separate};
use hl_schema::{Clock, Event, Id, Read};
use std::collections::{BTreeMap, BTreeSet};

/// One event, with every place it is stored. After a restore the same event can be in two logs.
#[derive(Clone)]
pub struct Node {
    pub event: Event,
    pub collection: String,
    pub places: Vec<(Id, u64)>,
    pub seen: BTreeMap<Id, u64>,
}

impl Node {
    pub fn display_key(&self) -> (String, Clock, Id) {
        (self.event.at.instant.clone(), self.event.clock, self.event.id)
    }
}

#[derive(Default)]
pub struct Graph {
    pub nodes: Vec<Node>,
    pub by_id: BTreeMap<Id, usize>,
    /// Names for the places of entries that share an ID, and the ID that each has now.
    pub names: BTreeMap<Id, Id>,
    /// Entries that reuse the ID of a different event. They count under another ID.
    pub reused: Vec<(Id, u64)>,
    resolutions: Vec<Resolution>,
    /// What each retracted entry was about, see [`Graph::settle`].
    pub topics: BTreeMap<usize, BTreeSet<String>>,
}

struct Resolution {
    node: usize,
    conflict: BTreeSet<usize>,
    keep: BTreeSet<usize>,
}

/// What remains of a group of events that may contradict each other.
#[derive(Default)]
pub struct Settled {
    /// Events that count.
    pub counts: Vec<usize>,
    /// Events whose resolution no longer holds, with those that opened it again.
    pub reopened: BTreeSet<usize>,
    /// Resolutions that no longer hold.
    undone: BTreeSet<usize>,
    /// Groups a valid resolution kept together.
    kept: Vec<BTreeSet<usize>>,
}

impl Settled {
    pub fn kept_together(&self, a: usize, b: usize) -> bool {
        self.kept.iter().any(|k| k.contains(&a) && k.contains(&b))
    }
}

impl Graph {
    pub fn new(items: &[Item]) -> Self {
        let (items, reused, names) = separate(items);
        let mut copies: BTreeMap<Id, Vec<&Item>> = BTreeMap::new();
        for i in items.iter() {
            copies.entry(i.event.id).or_default().push(i);
        }
        let mut graph = Self { reused, names, ..Self::default() };
        for (id, mut list) in copies {
            // The arrival order must not matter.
            list.sort_by_key(|i| (i.log, i.seq));
            let first = list[0];
            let mut node = Node {
                event: first.event.clone(),
                collection: first.collection.clone(),
                places: vec![],
                seen: BTreeMap::new(),
            };
            for i in list {
                node.places.push((i.log, i.seq));
                for (log, seq) in &i.event.seen {
                    let s = node.seen.entry(*log).or_insert(*seq);
                    *s = (*s).max(*seq);
                }
            }
            graph.by_id.insert(id, graph.nodes.len());
            graph.nodes.push(node);
        }
        graph.resolutions = (0..graph.nodes.len())
            .filter(|i| graph.nodes[*i].event.kind == "ConflictResolved")
            .map(|node| {
                let ids = |field| graph.nodes_in(node, field);
                Resolution { node, conflict: ids("conflict"), keep: ids("keep") }
            })
            .collect();
        graph
    }

    fn nodes_in(&self, node: usize, field: &str) -> BTreeSet<usize> {
        let list = self.nodes[node].event.data.get(field).and_then(|v| v.as_array());
        list.into_iter().flatten().filter_map(|v| self.by_id.get(&v.as_fixed::<16>().ok()?).copied()).collect()
    }

    pub fn knows(&self, b: usize, a: usize) -> bool {
        let (a, b) = (&self.nodes[a], &self.nodes[b]);
        a.places.iter().any(|(log, seq)| {
            b.seen.get(log).is_some_and(|s| s >= seq) || b.places.iter().any(|(l, s)| l == log && s > seq)
        })
    }
    /// `a` was written before `b`, and the author of `b` could know it. Two that claim to know each other are concurrent.
    pub fn before(&self, a: usize, b: usize) -> bool {
        a != b && self.knows(b, a) && !self.knows(a, b)
    }
    pub fn concurrent(&self, a: usize, b: usize) -> bool {
        a != b && !self.before(a, b) && !self.before(b, a)
    }
    /// Those that no other one in the list comes after.
    pub fn latest(&self, list: &[usize]) -> Vec<usize> {
        let mut out: Vec<usize> = list.iter().copied().filter(|a| !list.iter().any(|b| self.before(*a, *b))).collect();
        // Every other one leads to one of these, unless somebody lied about what they knew and made a ring. Then
        // nothing in it is older than the rest, and hiding all of it would be worst.
        let mut rest: Vec<usize> = list.iter().copied().filter(|a| !out.contains(a)).collect();
        let mut from = out.clone();
        while let Some(b) = from.pop() {
            let (older, others) = rest.into_iter().partition::<Vec<_>, _>(|a| self.before(*a, b));
            from.extend(older);
            rest = others;
        }
        out.extend(rest);
        out
    }

    /// For groups where a later event replaces the earlier ones: those that nothing replaced. More than one is a
    /// conflict. What an undone resolution brought back is replaced only by an event that knew of that resolution.
    pub fn standing(&self, group: &[usize], topic: &str) -> Vec<usize> {
        let settled = self.settle(group, topic);
        let mut out: BTreeSet<usize> = self.latest(&settled.counts).into_iter().collect();
        let informed: Vec<usize> =
            settled.counts.iter().copied().filter(|e| settled.undone.iter().all(|r| self.before(*r, *e))).collect();
        out.extend(settled.reopened.iter().filter(|r| !informed.iter().any(|e| self.before(**r, *e))));
        let mut out: Vec<usize> = out.into_iter().collect();
        out.sort_by_key(|i| self.nodes[*i].display_key());
        out
    }

    /// Applies the resolutions that concern this group. `topic` names what the group is about: a decision still holds
    /// after one of its entries was retracted, so what it put aside does not come back.
    pub fn settle(&self, group: &[usize], topic: &str) -> Settled {
        let mut out = Settled::default();
        let relevant: Vec<usize> = (0..self.resolutions.len())
            // Only a decision between entries that are about the same thing. One that lists entries about different
            // things ends no conflict, so it cannot make a dose disappear.
            .filter(|r| {
                let c = &self.resolutions[*r].conflict;
                let gone = |e| self.topics.get(e).is_some_and(|t| t.contains(topic));
                !c.is_empty() && c.iter().all(|e| group.contains(e) || gone(e))
            })
            .collect();
        for e in group {
            // The last decision about this event. A decision about others does not undo it.
            let about: Vec<usize> =
                relevant.iter().copied().filter(|r| self.resolutions[*r].conflict.contains(e)).collect();
            let last: Vec<&Resolution> = about
                .iter()
                .filter(|a| !about.iter().any(|b| self.before(self.resolutions[**a].node, self.resolutions[*b].node)))
                .map(|r| &self.resolutions[*r])
                .collect();
            let newcomers: Vec<usize> =
                last.iter().flat_map(|r| group.iter().copied().filter(|n| self.concurrent(*n, r.node))).collect();
            let keep = last.iter().filter(|r| r.keep.contains(e)).count();
            let agreed = keep == 0 || keep == last.len();
            if !newcomers.is_empty() || !agreed {
                out.undone.extend(last.iter().map(|r| r.node));
                for r in &last {
                    // Not what someone has decided again since then.
                    let decided = |x: &usize| {
                        let mut all = relevant.iter().map(|b| &self.resolutions[*b]);
                        all.any(|b| b.conflict.contains(x) && self.before(r.node, b.node))
                    };
                    let back = newcomers.iter().chain(&r.conflict).copied();
                    out.reopened.extend(back.filter(|x| !decided(x)));
                }
                out.counts.push(*e);
            } else if last.is_empty() {
                out.counts.push(*e);
            } else if keep > 0 {
                out.counts.push(*e);
                out.kept.extend(last.iter().map(|r| r.keep.clone()));
            }
        }
        // An event that opened a conflict again brings back everything the resolution had put aside.
        for e in out.reopened.clone() {
            if !out.counts.contains(&e) {
                out.counts.push(e);
            }
        }
        out.counts.sort_unstable();
        out
    }
}
