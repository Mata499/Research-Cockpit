use std::fmt::Display;

pub type AppResult<T> = Result<T, String>;

pub fn err<E: Display>(error: E) -> String {
    error.to_string()
}
