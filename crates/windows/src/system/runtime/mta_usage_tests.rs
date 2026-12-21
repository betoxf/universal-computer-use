use super::*;
use crate::system::runtime::hresult::S_OK;

const E_OUTOFMEMORY_HRESULT: i32 = 0x8007_000E_u32 as i32;

#[test]
fn mta_usage_success_and_failure_split_on_hresult_sign() {
    assert_eq!(classify_mta_usage_hresult(S_OK), Ok(()));
    assert_eq!(
        classify_mta_usage_hresult(E_OUTOFMEMORY_HRESULT),
        Err(E_OUTOFMEMORY_HRESULT)
    );
    assert_eq!(classify_mta_usage_hresult(1), Ok(()));
}
