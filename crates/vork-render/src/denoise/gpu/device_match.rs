//! PCI identity is valid only when both drivers expose the complete address.
pub(super) fn same_pci(renderer: Option<[u32; 4]>, oidn: Option<[u32; 4]>) -> bool {
    renderer.is_some() && renderer == oidn
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pci_match_requires_all_components_and_both_addresses() {
        let address = [0, 3, 0, 0];
        assert!(same_pci(Some(address), Some(address)));
        assert!(same_pci(Some([0; 4]), Some([0; 4])));
        assert!(!same_pci(None, None));
        assert!(!same_pci(None, Some(address)));
        assert!(!same_pci(Some(address), None));
        for component in 0..4 {
            let mut other = address;
            other[component] += 1;
            assert!(!same_pci(Some(address), Some(other)));
        }
    }
}
