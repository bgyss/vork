//! Compiler workers inherit the session candidate's input observations. Native
//! pipeline workers carry that candidate explicitly in the shader scene.
use std::{cell::RefCell, sync::{Arc, Mutex}};
use vork_slang::InstalledInputs;

pub(crate) type Capture = Arc<Mutex<InstalledInputs>>;
thread_local! {
    static CURRENT: RefCell<Option<Capture>> = const { RefCell::new(None) };
}

pub(crate) struct Scope {
    previous: Option<Capture>,
    _host: Option<vork_inputs::Scope>,
}
impl Drop for Scope {
    fn drop(&mut self) { CURRENT.with(|c| c.replace(self.previous.take())); }
}
pub(crate) fn enter(inputs: Option<Capture>) -> Scope {
    let host = inputs.as_ref().and_then(|capture| capture.lock().unwrap().host.enter_worker());
    Scope { previous: CURRENT.with(|c| c.replace(inputs)), _host: host }
}
pub(crate) fn current() -> Option<Capture> { CURRENT.with(|c| c.borrow().clone()) }
pub(crate) fn record(identity: &vork_slang::InputIdentity) -> anyhow::Result<()> {
    if let Some(inputs) = current() { inputs.lock().unwrap().record(identity)?; }
    Ok(())
}

/// A retained child can still own native compiler workers from its installation.
/// Import their receipt into the candidate that is about to publish the picture.
pub(crate) fn include_installed(child: Option<&Capture>) -> anyhow::Result<()> {
    if let Some(parent) = current() {
        let child = child.ok_or_else(|| anyhow::anyhow!("embedded world has no compiler input receipt"))?;
        if !Arc::ptr_eq(&parent, child) {
            let reads = child.lock().unwrap().clone();
            parent.lock().unwrap().include(&reads)?;
        }
    }
    Ok(())
}
