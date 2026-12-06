//! Reusable press-callback collection shared by `controls` builders.

use std::rc::Rc;

use rune::{El, Tx};

/// Reusable cloneable press-callback collection for `controls` builders.
#[derive(Clone, Default)]
pub(crate) struct ControlActs(Vec<Rc<dyn Fn(El) -> El>>);

impl ControlActs {
    pub(crate) fn press<S: 'static>(&mut self, f: impl Fn(&mut S) + 'static) {
        let f = Rc::new(f);
        self.0.push(Rc::new(move |e: El| {
            let f = Rc::clone(&f);
            e.on_press(move |s: &mut S| f(s))
        }));
    }

    pub(crate) fn press_tx<S: 'static>(&mut self, f: impl Fn(&mut S, &mut Tx) + 'static) {
        let f = Rc::new(f);
        self.0.push(Rc::new(move |e: El| {
            let f = Rc::clone(&f);
            e.on_press_tx(move |s: &mut S, tx: &mut Tx| f(s, tx))
        }));
    }

    #[inline]
    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub(crate) fn apply(&self, mut el: El, enabled: bool) -> El {
        if enabled {
            for attach in &self.0 {
                el = attach(el);
            }
        }
        el
    }
}
