use crate::annotation::{Geometry, Mark};
use std::collections::VecDeque;

const LIMIT: usize = 100;

/// A gesture affects just one item. Unchanged image pixels are never in history.
struct Change {
    index: usize,
    before: Option<Mark>,
    after: Option<Mark>,
}
#[derive(Default)]
pub(super) struct Document {
    pub marks: Vec<Mark>,
    pub selected: Option<usize>,
    pub node: Option<usize>,
    undo: VecDeque<Change>,
    redo: Vec<Change>,
}

impl Document {
    pub fn dirty(&self) -> bool {
        !self.marks.is_empty()
    }
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }
    pub fn select(&mut self, i: Option<usize>) {
        self.selected =
            i.filter(|&i| !matches!(&self.marks[i].geometry, Geometry::Cutout(c) if c.hole()));
        self.node = None;
    }
    pub fn current(&self) -> Option<&Mark> {
        self.selected.and_then(|i| self.marks.get(i))
    }
    pub fn record(&mut self, index: usize, before: Option<Mark>, after: Option<Mark>) {
        if before == after {
            return;
        }
        self.redo.clear();
        if self.undo.len() == LIMIT {
            self.undo.pop_front();
        }
        self.undo.push_back(Change {
            index,
            before,
            after,
        });
    }
    pub fn add(&mut self, m: Mark) {
        let i = self.marks.len();
        self.marks.push(m.clone());
        self.record(i, None, Some(m));
        self.select(Some(i));
    }
    pub fn edit(&mut self, edit: impl FnOnce(&mut Mark)) {
        if let Some(i) = self.selected {
            let before = self.marks[i].clone();
            edit(&mut self.marks[i]);
            self.record(i, Some(before), Some(self.marks[i].clone()));
        }
    }
    pub fn delete(&mut self) {
        if let Some(i) = self.selected {
            if let (Some(j), Geometry::Arrow(nodes)) = (self.node.take(), &self.marks[i].geometry) {
                if j > 0 && j + 1 < nodes.len() {
                    self.edit(|m| {
                        if let Geometry::Arrow(nodes) = &mut m.geometry {
                            nodes.remove(j);
                        }
                    });
                    return;
                }
            }
            let old = self.marks.remove(i);
            self.record(i, Some(old), None);
            self.select(None);
        }
    }
    pub fn history(&mut self, redo: bool) {
        let Some(step) = (if redo {
            self.redo.pop()
        } else {
            self.undo.pop_back()
        }) else {
            return;
        };
        let (from, to) = if redo {
            (&step.before, &step.after)
        } else {
            (&step.after, &step.before)
        };
        if from.is_some() {
            self.marks.remove(step.index);
        }
        if let Some(m) = to {
            self.marks.insert(step.index, m.clone());
        }
        self.select(to.as_ref().map(|_| step.index));
        if redo {
            self.undo.push_back(step);
        } else {
            self.redo.push(step);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::annotation::{midpoints, nearest_span, Point, Style};
    fn arrow() -> Mark {
        Mark {
            geometry: Geometry::Arrow(vec![
                Point { x: 5., y: 20. },
                Point { x: 60., y: 70. },
                Point { x: 120., y: 20. },
            ]),
            style: Style {
                color: (1., 0., 0., 1.),
                width: 2.,
                text_size: 12.,
                ..Style::default()
            },
        }
    }
    #[test]
    fn curve_and_history_follow_nodes() {
        let mut doc = Document::default();
        let m = arrow();
        let Geometry::Arrow(nodes) = &m.geometry else {
            unreachable!()
        };
        for (i, mid) in midpoints(nodes).enumerate() {
            assert!(m.hit_test(mid, 1.));
            assert_eq!(nearest_span(nodes, mid).unwrap().0, i);
        }
        assert!(m.bounds().unwrap().3 >= 70.);
        assert!(!m.hit_test(Point { x: 60., y: 20. }, 2.));
        doc.add(m.clone());
        doc.node = Some(1);
        doc.delete();
        assert_eq!(doc.current().unwrap().handles().len(), 2);
        doc.history(false);
        assert_eq!(doc.current(), Some(&m));
        doc.history(false);
        assert!(!doc.dirty());
        doc.history(true);
        doc.edit(|m| m.translate(-2., 4.));
        assert!(!doc.can_redo());
        doc.delete();
        assert!(!doc.dirty());
        doc.history(false);
        assert_eq!(doc.marks[0].handles()[1], Point { x: 58., y: 74. });
    }
    #[test]
    fn history_is_bounded_and_ignores_noops() {
        let mut doc = Document::default();
        for _ in 0..=LIMIT {
            doc.add(arrow());
        }
        doc.edit(|_| {});
        for _ in 0..=LIMIT {
            doc.history(false);
        }
        assert_eq!(doc.marks.len(), 1);
        assert!(doc.dirty());
    }
}
