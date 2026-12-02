//! Fixed values that outlived `ContentLimits` (#1168 decision 11) live
//! beside what they bound; this module keeps their profile tests.

#[cfg(test)]
#[path = "../tests/services_limits_tests.rs"]
mod tests;
