use std::{io, marker::PhantomData, rc::Rc};

use windows::Win32::System::Com::{
    COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
};

/// Balances this thread's COM initialization, including a successful nested initialization.
pub struct Apartment {
    _thread: PhantomData<Rc<()>>,
}

impl Apartment {
    pub fn sta() -> io::Result<Self> {
        // SAFETY: No reserved pointer is supplied. The non-Send guard balances every successful
        // initialization on this same thread, and a failed initialization creates no guard.
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) }
            .ok()
            .map_err(crate::error::io_error)?;
        Ok(Self {
            _thread: PhantomData,
        })
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: This guard represents one successful initialization and cannot change threads.
        unsafe { CoUninitialize() };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Com::COINIT_MULTITHREADED;

    #[test]
    fn nested_apartments_are_balanced_before_thread_reuse() {
        std::thread::spawn(|| {
            let first = Apartment::sta().unwrap();
            let second = Apartment::sta().unwrap();
            drop(second);
            // SAFETY: This failed mode change acquires no initialization reference.
            assert!(unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_err());
            drop(first);
            // SAFETY: Both STA guards have released their references on this fresh thread.
            let initialized = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            assert!(initialized.is_ok(), "{initialized:?}");
            // SAFETY: Balances the preceding successful MTA initialization on this thread.
            unsafe { CoUninitialize() };
        })
        .join()
        .unwrap();
    }
}
