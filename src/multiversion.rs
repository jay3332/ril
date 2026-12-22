//! Makes use of instructions that not every processor supports.

/// Compiles a function twice, and picks the version for newer x86 processors if they support everything that it uses.
///
/// Everything that is called by the function has to be inlined in order to benefit from this, so what matters
/// for the speed should be `#[inline(always)]`.
#[allow(unused_macros)] // what is used depends on the enabled features
macro_rules! multiversion {
    (
        $(#[$meta:meta])*
        $vis:vis fn $name:ident($($arg:ident: $type:ty),* $(,)?) $(-> $return:ty)? $body:block
    ) => {
        $(#[$meta])*
        $vis fn $name($($arg: $type),*) $(-> $return)? {
            #[inline(always)]
            fn generic($($arg: $type),*) $(-> $return)? $body

            #[cfg(target_arch = "x86_64")]
            {
                #[target_feature(enable = "avx2,bmi1,bmi2,lzcnt")]
                unsafe fn modern($($arg: $type),*) $(-> $return)? {
                    generic($($arg),*)
                }

                if std::arch::is_x86_feature_detected!("avx2")
                    && std::arch::is_x86_feature_detected!("bmi1")
                    && std::arch::is_x86_feature_detected!("bmi2")
                    && std::arch::is_x86_feature_detected!("lzcnt")
                {
                    // SAFETY: all of the features are available
                    return unsafe { modern($($arg),*) };
                }
            }
            generic($($arg),*)
        }
    };
}
