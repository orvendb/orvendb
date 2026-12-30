use super::BranchError;

pub const MAX_BRANCH_NAME_BYTES: usize = 63;

pub fn validate_branch_name(name: &str) -> Result<(), BranchError> {
    let bytes = name.as_bytes();
    if bytes.is_empty()
        || bytes.len() > MAX_BRANCH_NAME_BYTES
        || !bytes
            .iter()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || *byte == b'-')
        || !bytes.first().is_some_and(u8::is_ascii_alphanumeric)
        || !bytes.last().is_some_and(u8::is_ascii_alphanumeric)
    {
        return Err(BranchError::InvalidName);
    }
    Ok(())
}
