const PSP_PHYSICAL_ADDRESS_MASK: u32 = 0x1fff_ffff;
const PSP_UNCACHED_SEGMENT: u32 = 0x4000_0000;

/// Select the PSP cache-through alias used for CPU access to eDRAM.
pub(crate) const fn uncached_address(address: u32) -> u32 {
    (address & PSP_PHYSICAL_ADDRESS_MASK) | PSP_UNCACHED_SEGMENT
}

/// Return the GE/physical address portion of a PSP cached or uncached pointer.
pub(crate) const fn physical_address(address: u32) -> u32 {
    address & PSP_PHYSICAL_ADDRESS_MASK
}

/// Convert an SDK eDRAM pointer to the uncached PSP address alias.
pub(crate) fn uncached_pointer<T>(pointer: *mut T) -> *mut T {
    uncached_address(pointer as usize as u32) as usize as *mut T
}

#[cfg(test)]
mod tests {
    use super::{physical_address, uncached_address, uncached_pointer};

    #[test]
    fn edram_addresses_are_normalized_to_the_uncached_cpu_alias() {
        assert_eq!(uncached_address(0x0400_0000), 0x4400_0000);
        assert_eq!(uncached_address(0x4400_0000), 0x4400_0000);
        assert_eq!(uncached_address(0x0400_2000), 0x4400_2000);
    }

    #[test]
    fn physical_address_strips_the_cached_or_uncached_segment_bits() {
        assert_eq!(physical_address(0x0400_2000), 0x0400_2000);
        assert_eq!(physical_address(0x4400_2000), 0x0400_2000);
    }

    #[test]
    fn pointer_conversion_selects_the_uncached_edram_alias() {
        let direct = 0x0400_2000_usize as *mut u8;
        let uncached = uncached_pointer(direct);
        assert_eq!(uncached as usize, 0x4400_2000);
    }
}
