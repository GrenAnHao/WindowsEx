use shell_ui::{CONCENTRIC_CORNER_SPECS, CONCENTRICITY_MAX_ERROR_DIP};

#[test]
fn redline_concentric_corner_tokens_satisfy_equation() {
    assert!(!CONCENTRIC_CORNER_SPECS.is_empty());
    for spec in CONCENTRIC_CORNER_SPECS {
        let err = spec.error_dip();
        assert!(
            err <= CONCENTRICITY_MAX_ERROR_DIP,
            "{}: |{} - ({} + {})| = {err} > {CONCENTRICITY_MAX_ERROR_DIP}",
            spec.name,
            spec.r_outer,
            spec.r_inner,
            spec.padding
        );
    }
}

