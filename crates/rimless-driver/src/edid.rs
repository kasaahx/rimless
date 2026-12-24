use rimless_proto::PhysicalSizeMm;

/// Parses exact physical dimensions (mm) from a standard 128-byte VESA EDID block.
/// Prefers the 12-bit Detailed Timing Descriptor (bytes 66..68), falling back to basic
/// display parameters (bytes 21..22 in centimeters).
pub fn parse_edid_physical_mm(edid: &[u8]) -> Option<PhysicalSizeMm> {
    if edid.len() < 128 {
        return None;
    }
    // Check Detailed Timing Descriptor #1 (offset 54) when pixel clock != 0.
    let pixel_clock = u16::from_le_bytes([edid[54], edid[55]]);
    if pixel_clock != 0 {
        let h_mm = (edid[66] as u32) | (((edid[68] as u32) >> 4) << 8);
        let v_mm = (edid[67] as u32) | (((edid[68] as u32) & 0x0f) << 8);
        if (100..=3000).contains(&h_mm) && (80..=2000).contains(&v_mm) {
            return Some(PhysicalSizeMm {
                width_mm: h_mm as f32,
                height_mm: v_mm as f32,
            });
        }
    }
    let h_cm = edid[21] as u32;
    let v_cm = edid[22] as u32;
    if h_cm > 0 && v_cm > 0 {
        return Some(PhysicalSizeMm {
            width_mm: (h_cm * 10) as f32,
            height_mm: (v_cm * 10) as f32,
        });
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_12bit_detailed_timing_descriptor_millimeters() {
        // 27" monitor: 597mm x 336mm -> 0x255 x 0x150
        let mut edid = [0u8; 128];
        edid[21] = 60;
        edid[22] = 34;
        edid[54] = 0x10; // non-zero pixel clock
        edid[66] = 0x55; // h_mm low 8 bits
        edid[67] = 0x50; // v_mm low 8 bits
        edid[68] = (0x02 << 4) | 0x01; // h_mm high 4 bits = 2, v_mm high 4 bits = 1
        let mm = parse_edid_physical_mm(&edid).expect("valid DTD mm");
        assert_eq!(mm.width_mm, 597.0);
        assert_eq!(mm.height_mm, 336.0);
    }

    #[test]
    fn falls_back_to_basic_centimeter_fields_when_dtd_missing() {
        let mut edid = [0u8; 128];
        edid[21] = 53; // 530 mm
        edid[22] = 30; // 300 mm
        let mm = parse_edid_physical_mm(&edid).expect("fallback cm -> mm");
        assert_eq!(mm.width_mm, 530.0);
        assert_eq!(mm.height_mm, 300.0);
    }

    #[test]
    fn rejects_truncated_or_empty_edid_blocks() {
        assert!(parse_edid_physical_mm(&[0u8; 64]).is_none());
        assert!(parse_edid_physical_mm(&[0u8; 128]).is_none());
    }
}
