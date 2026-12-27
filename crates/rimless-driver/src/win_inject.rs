/// Windows `LLKHF_INJECTED` bit in `KBDLLHOOKSTRUCT.flags`.
pub(crate) const LLKHF_INJECTED: u32 = 0x10;

/// Dummy VK Windows injects during a Win-key chord so releasing Win alone does not open Start.
pub(crate) const WINDOWS_WIN_CHORD_MASK_VK: u32 = 0xE8;

/// `dwExtraInfo` Windows writes onto injected companion keys while a Win chord is active.
/// Observed on the live Win+Ctrl+Arrow virtual-desktop path after `SendInput`.
pub(crate) const WINDOWS_WIN_CHORD_EXTRA_INFO: u32 = 0x5754_5950;

/// Returns true for injected Win-chord companion events whose `dwExtraInfo` was rewritten
/// by Windows, so the Rimless magic tag is no longer present.
///
/// These events must still reach the OS (`Win+Ctrl+Arrow` virtual desktops), but they must
/// not enter the capture queue: while `Receiving`, any captured `Key` is treated as local
/// reclaim and would snap control back to the sender.
pub(crate) fn is_windows_win_chord_companion(vk: u32, extra_info: usize, flags: u32) -> bool {
    if flags & LLKHF_INJECTED == 0 {
        return false;
    }
    vk == WINDOWS_WIN_CHORD_MASK_VK
        || extra_info == WINDOWS_WIN_CHORD_EXTRA_INFO as usize
        || (extra_info as u32) == WINDOWS_WIN_CHORD_EXTRA_INFO
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn win_chord_mask_key_is_companion_only_when_injected() {
        assert!(is_windows_win_chord_companion(
            WINDOWS_WIN_CHORD_MASK_VK,
            0x5754_5950,
            LLKHF_INJECTED
        ));
        assert!(!is_windows_win_chord_companion(
            WINDOWS_WIN_CHORD_MASK_VK,
            0x5754_5950,
            0
        ));
    }

    #[test]
    fn rewritten_ctrl_and_arrow_downs_are_companions() {
        // Probe on Win11: Ctrl/Arrow downs in a Win chord arrive injected with extraInfo rewritten.
        assert!(is_windows_win_chord_companion(
            0xA2,
            0x5754_5950,
            LLKHF_INJECTED
        ));
        assert!(is_windows_win_chord_companion(
            0x27,
            0x5754_5950,
            LLKHF_INJECTED | 0x01
        ));
    }

    #[test]
    fn physical_keys_and_other_injected_keys_are_not_companions() {
        assert!(!is_windows_win_chord_companion(0xA2, 0, 0));
        assert!(!is_windows_win_chord_companion(0x41, 0, LLKHF_INJECTED));
        assert!(!is_windows_win_chord_companion(
            0x5B,
            0x5353_0001,
            LLKHF_INJECTED
        ));
    }
}
