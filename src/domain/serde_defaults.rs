pub fn default_true() -> bool {
    true
}

pub fn is_false(value: &bool) -> bool {
    !*value
}

/// Distinguishes an omitted field from an explicit JSON `null`.
pub(super) fn deserialize_some<'de, T, D>(deserializer: D) -> Result<Option<T>, D::Error>
where
    T: serde::Deserialize<'de>,
    D: serde::Deserializer<'de>,
{
    T::deserialize(deserializer).map(Some)
}
