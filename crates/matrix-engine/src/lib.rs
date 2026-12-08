#![cfg_attr(not(feature = "std"), no_std)]

extern crate alloc;

pub mod button;
pub mod fonts;
pub mod framebuffer;
pub mod mapping;
pub mod planes;
pub mod renderer;
pub mod schema;

pub use button::{ButtonConfig, ButtonEvent, ButtonStateMachine};
pub use framebuffer::{Framebuffer, COLS, ROWS, TOTAL_PIXELS};
pub use mapping::{Rotation, INVERSE_POSITIONS, POSITIONS};
pub use planes::{compile_planes, reconstruct_logical, BitPlanes, GAMMA_LUT, GRAY_LEVELS, PWM_THRESHOLDS};
pub use renderer::{AppCommand, BrightnessMode, MatrixApp, SlideInfo, TestPattern};
pub use schema::{
    ActivityStats, ListingStats, MarketplaceStats, MostViewedToday, SellerStats, TopMake, UserStats,
};
