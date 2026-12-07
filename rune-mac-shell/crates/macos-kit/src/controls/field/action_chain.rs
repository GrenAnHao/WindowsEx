//! Non-generic event chains that compose multiple builder hooks without overwriting.

use std::any::Any;
use std::rc::Rc;

use rune::{El, KeyEvent, Tx};

use super::{AnyBoolTxCb, AnyKeyTxCb, AnyTxCb, FocusAttachFn, KeyAttachFn, TxAttachFn};
#[derive(Default)]
pub(super) struct TxActionChain {
    cbs: Vec<AnyTxCb>,
    attach: Option<TxAttachFn>,
}

impl TxActionChain {
    pub(super) fn is_empty(&self) -> bool {
        self.cbs.is_empty()
    }

    fn push_with<S: 'static>(
        &mut self,
        front: bool,
        f: impl Fn(&mut S, &mut Tx) + 'static,
        make_attach: fn(El, Vec<AnyTxCb>) -> El,
    ) {
        let cb: AnyTxCb = Rc::new(move |any: &mut dyn Any, tx: &mut Tx| {
            if let Some(s) = any.downcast_mut::<S>() {
                f(s, tx);
            }
        });
        if front {
            self.cbs.insert(0, cb);
        } else {
            self.cbs.push(cb);
        }
        if self.attach.is_none() {
            self.attach = Some(Box::new(make_attach));
        }
    }

    pub(super) fn push_press<S: 'static>(&mut self, front: bool, f: impl Fn(&mut S, &mut Tx) + 'static) {
        fn attach_press<S: 'static>(el: El, cbs: Vec<AnyTxCb>) -> El {
            el.on_press_tx(move |s: &mut S, tx: &mut Tx| {
                let any: &mut dyn Any = s;
                for cb in &cbs {
                    cb(any, tx);
                }
            })
        }
        self.push_with(front, f, attach_press::<S>);
    }

    pub(super) fn push_input_change<S: 'static>(&mut self, f: impl Fn(&mut S, &mut Tx) + 'static) {
        fn attach_change<S: 'static>(el: El, cbs: Vec<AnyTxCb>) -> El {
            el.on_input_change(move |s: &mut S, tx: &mut Tx| {
                let any: &mut dyn Any = s;
                for cb in &cbs {
                    cb(any, tx);
                }
            })
        }
        self.push_with(false, f, attach_change::<S>);
    }

    pub(super) fn push_input_selection<S: 'static>(&mut self, f: impl Fn(&mut S, &mut Tx) + 'static) {
        fn attach_sel<S: 'static>(el: El, cbs: Vec<AnyTxCb>) -> El {
            el.on_input_selection(move |s: &mut S, tx: &mut Tx| {
                let any: &mut dyn Any = s;
                for cb in &cbs {
                    cb(any, tx);
                }
            })
        }
        self.push_with(false, f, attach_sel::<S>);
    }

    pub(super) fn push_submit<S: 'static>(&mut self, f: impl Fn(&mut S, &mut Tx) + 'static) {
        fn attach_submit<S: 'static>(el: El, cbs: Vec<AnyTxCb>) -> El {
            el.on_submit(move |s: &mut S, tx: &mut Tx| {
                let any: &mut dyn Any = s;
                for cb in &cbs {
                    cb(any, tx);
                }
            })
        }
        self.push_with(false, f, attach_submit::<S>);
    }

    pub(super) fn apply(self, el: El, enabled: bool) -> El {
        if !enabled || self.cbs.is_empty() {
            return el;
        }
        if let Some(attach) = self.attach {
            attach(el, self.cbs)
        } else {
            el
        }
    }
}

#[derive(Default)]
pub(super) struct FocusActionChain {
    cbs: Vec<AnyBoolTxCb>,
    attach: Option<FocusAttachFn>,
}

impl FocusActionChain {
    pub(super) fn push<S: 'static>(&mut self, f: impl Fn(&mut S, bool, &mut Tx) + 'static) {
        self.cbs.push(Rc::new(move |any: &mut dyn Any, focused, tx: &mut Tx| {
            if let Some(s) = any.downcast_mut::<S>() {
                f(s, focused, tx);
            }
        }));
        if self.attach.is_none() {
            self.attach = Some(Box::new(|el: El, cbs| {
                el.on_focus_change(move |s: &mut S, focused: bool, tx: &mut Tx| {
                    let any: &mut dyn Any = s;
                    for cb in &cbs {
                        cb(any, focused, tx);
                    }
                })
            }));
        }
    }

    pub(super) fn apply(self, el: El, enabled: bool) -> El {
        if !enabled || self.cbs.is_empty() {
            return el;
        }
        if let Some(attach) = self.attach {
            attach(el, self.cbs)
        } else {
            el
        }
    }
}

#[derive(Default)]
pub(super) struct KeyActionChain {
    observers: Vec<AnyTxCb>,
    handlers: Vec<AnyKeyTxCb>,
    fallback: Vec<AnyKeyTxCb>,
    attach: Option<KeyAttachFn>,
}

impl KeyActionChain {
    fn ensure_attacher<S: 'static>(&mut self) {
        if self.attach.is_none() {
            self.attach = Some(Box::new(|el: El, observers, handlers, fallback| {
                el.on_input_key(move |s: &mut S, ev: &KeyEvent, tx: &mut Tx| {
                    let any: &mut dyn Any = s;
                    for obs in &observers {
                        obs(any, tx);
                    }
                    for h in &handlers {
                        if h(any, ev, tx) {
                            return true;
                        }
                    }
                    for fb in &fallback {
                        if fb(any, ev, tx) {
                            return true;
                        }
                    }
                    false
                })
            }));
        }
    }

    pub(super) fn push_observer<S: 'static>(&mut self, f: impl Fn(&mut S, &mut Tx) + 'static) {
        self.observers.push(Rc::new(move |any: &mut dyn Any, tx: &mut Tx| {
            if let Some(s) = any.downcast_mut::<S>() {
                f(s, tx);
            }
        }));
        self.ensure_attacher::<S>();
    }

    pub(super) fn push_handler<S: 'static>(&mut self, f: impl Fn(&mut S, &KeyEvent, &mut Tx) -> bool + 'static) {
        self.handlers
            .push(Rc::new(move |any: &mut dyn Any, ev: &KeyEvent, tx: &mut Tx| {
                any.downcast_mut::<S>().is_some_and(|s| f(s, ev, tx))
            }));
        self.ensure_attacher::<S>();
    }

    pub(super) fn push_fallback<S: 'static>(
        &mut self,
        f: impl Fn(&mut S, &KeyEvent, &mut Tx) -> bool + 'static,
    ) {
        self.fallback
            .push(Rc::new(move |any: &mut dyn Any, ev: &KeyEvent, tx: &mut Tx| {
                any.downcast_mut::<S>().is_some_and(|s| f(s, ev, tx))
            }));
        self.ensure_attacher::<S>();
    }

    pub(super) fn apply(self, el: El, enabled: bool) -> El {
        if !enabled
            || (self.observers.is_empty()
                && self.handlers.is_empty()
                && self.fallback.is_empty())
        {
            return el;
        }
        if let Some(attach) = self.attach {
            attach(el, self.observers, self.handlers, self.fallback)
        } else {
            el
        }
    }
}
