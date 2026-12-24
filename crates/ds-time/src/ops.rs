//! `+` and `-` with a [`jiff::SignedDuration`], from a type's
//! `checked_add_signed` and `signed_duration_since`. As in chrono, a result
//! outside the range panics: an operator has no other way to refuse.

macro_rules! duration_ops {
    ($ty:ty) => {
        impl std::ops::Add<jiff::SignedDuration> for $ty {
            type Output = Self;

            fn add(self, duration: jiff::SignedDuration) -> Self {
                self.checked_add_signed(duration)
                    .expect("the result is outside the range of ds_time")
            }
        }

        impl std::ops::Sub<jiff::SignedDuration> for $ty {
            type Output = Self;

            fn sub(self, duration: jiff::SignedDuration) -> Self {
                self.checked_sub_signed(duration)
                    .expect("the result is outside the range of ds_time")
            }
        }

        impl std::ops::AddAssign<jiff::SignedDuration> for $ty {
            fn add_assign(&mut self, duration: jiff::SignedDuration) {
                *self = *self + duration;
            }
        }

        impl std::ops::SubAssign<jiff::SignedDuration> for $ty {
            fn sub_assign(&mut self, duration: jiff::SignedDuration) {
                *self = *self - duration;
            }
        }

        impl std::ops::Sub for $ty {
            type Output = jiff::SignedDuration;

            fn sub(self, earlier: Self) -> jiff::SignedDuration {
                self.signed_duration_since(earlier)
            }
        }
    };
}
pub(crate) use duration_ops;
