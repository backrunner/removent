//! Raw IOHID gesture payload attachment for macOS 27+ dock swipes.

use super::{
    CG_PHASE_ENDED, CgEvent, FIELD_GESTURE_PHASE, FIELD_SWIPE_MASK, FIELD_SWIPE_MOTION,
    FIELD_SWIPE_POS_X, FIELD_SWIPE_POS_Y, FIELD_SWIPE_PROGRESS, FIELD_SWIPE_VEL_X,
    FIELD_SWIPE_VEL_Y,
};

const CG_EVENT_RAW_IOHID_PAYLOAD_TAG: u16 = 4205;
const IOHID_EVENT_TYPE_VELOCITY: u32 = 9;
const IOHID_EVENT_TYPE_FLUID_TOUCH_GESTURE: u32 = 23;
const IOHID_GESTURE_FLAVOR_DOCK_PRIMARY: u16 = 3;

unsafe extern "C" {
    fn mach_absolute_time() -> u64;
}

#[repr(C, packed)]
struct IoHidEventBase {
    size: u32,
    kind: u32,
    options: u32,
    depth: u8,
    reserved: [u8; 3],
}

#[repr(C, packed)]
struct IoHidFluidTouchGestureData {
    base: IoHidEventBase,
    position_x: i32,
    position_y: i32,
    position_z: i32,
    swipe_mask: u32,
    gesture_motion: u16,
    gesture_flavor: u16,
    swipe_progress: i32,
}

#[repr(C, packed)]
struct IoHidVelocityEventData {
    base: IoHidEventBase,
    velocity_x: i32,
    velocity_y: i32,
    velocity_z: i32,
}

#[repr(C, packed)]
struct IoHidSystemQueueElementHeader {
    timestamp: u64,
    sender_id: u64,
    options: u32,
    attribute_length: u32,
    event_count: u32,
}

const _: () = {
    assert!(std::mem::size_of::<IoHidEventBase>() == 16);
    assert!(std::mem::size_of::<IoHidFluidTouchGestureData>() == 40);
    assert!(std::mem::size_of::<IoHidVelocityEventData>() == 28);
    assert!(std::mem::size_of::<IoHidSystemQueueElementHeader>() == 28);
};

fn double_to_fixed1616(value: f64) -> i32 {
    if !value.is_finite() {
        return 0;
    }
    let scaled = value * 65536.0;
    if scaled >= f64::from(i32::MAX) {
        return i32::MAX;
    }
    if scaled <= f64::from(i32::MIN) {
        return i32::MIN;
    }
    let fixed = scaled as i32;
    if fixed == 0 && value != 0.0 {
        if value > 0.0 { 1 } else { -1 }
    } else {
        fixed
    }
}

pub(super) fn generate_iohid_payload(event: &CgEvent) -> Vec<u8> {
    let phase = event.get_int(FIELD_GESTURE_PHASE);
    let motion = event.get_int(FIELD_SWIPE_MOTION);
    let progress = event.get_double(FIELD_SWIPE_PROGRESS);
    let pos_x = event.get_double(FIELD_SWIPE_POS_X);
    let pos_y = event.get_double(FIELD_SWIPE_POS_Y);
    let vel_x = event.get_double(FIELD_SWIPE_VEL_X);
    let vel_y = event.get_double(FIELD_SWIPE_VEL_Y);
    let swipe_mask = event.get_int(FIELD_SWIPE_MASK);

    let include_velocity = vel_x != 0.0 || vel_y != 0.0 || phase == CG_PHASE_ENDED;
    let event_count = if include_velocity { 2 } else { 1 };
    let ts = event.timestamp();
    let timestamp = if ts != 0 {
        ts
    } else {
        unsafe { mach_absolute_time() }
    };

    let header = IoHidSystemQueueElementHeader {
        timestamp,
        sender_id: 0,
        options: 0,
        attribute_length: 0,
        event_count,
    };
    let fluid = IoHidFluidTouchGestureData {
        base: IoHidEventBase {
            size: std::mem::size_of::<IoHidFluidTouchGestureData>() as u32,
            kind: IOHID_EVENT_TYPE_FLUID_TOUCH_GESTURE,
            options: ((phase as u32) & 0xFF) << 24,
            depth: 0,
            reserved: [0; 3],
        },
        position_x: double_to_fixed1616(pos_x),
        position_y: double_to_fixed1616(pos_y),
        position_z: 0,
        swipe_mask: swipe_mask as u32,
        gesture_motion: motion as u16,
        gesture_flavor: IOHID_GESTURE_FLAVOR_DOCK_PRIMARY,
        swipe_progress: double_to_fixed1616(progress),
    };

    let mut payload = Vec::with_capacity(
        std::mem::size_of::<IoHidSystemQueueElementHeader>()
            + std::mem::size_of::<IoHidFluidTouchGestureData>()
            + if include_velocity {
                std::mem::size_of::<IoHidVelocityEventData>()
            } else {
                0
            },
    );
    push_bytes(&mut payload, &header);
    push_bytes(&mut payload, &fluid);
    if include_velocity {
        let vel = IoHidVelocityEventData {
            base: IoHidEventBase {
                size: std::mem::size_of::<IoHidVelocityEventData>() as u32,
                kind: IOHID_EVENT_TYPE_VELOCITY,
                options: 0,
                depth: 1,
                reserved: [0; 3],
            },
            velocity_x: double_to_fixed1616(vel_x),
            velocity_y: double_to_fixed1616(vel_y),
            velocity_z: 0,
        };
        push_bytes(&mut payload, &vel);
    }
    payload
}

fn push_bytes<T>(dst: &mut Vec<u8>, value: &T) {
    let slice = unsafe {
        std::slice::from_raw_parts((value as *const T).cast::<u8>(), std::mem::size_of::<T>())
    };
    dst.extend_from_slice(slice);
}

pub(super) fn augment_with_iohid_payload(event: &CgEvent) -> Result<CgEvent, String> {
    let mut bytes = event.to_data()?;
    if bytes.get(..4) != Some(&[0, 0, 0, 2]) {
        return Err("unexpected CGEventCreateData header".into());
    }
    let payload = generate_iohid_payload(event);
    let len = u16::try_from(payload.len()).map_err(|_| "IOHID payload too large".to_string())?;
    bytes.extend_from_slice(&len.to_be_bytes());
    bytes.extend_from_slice(&CG_EVENT_RAW_IOHID_PAYLOAD_TAG.to_be_bytes());
    bytes.extend_from_slice(&payload);
    CgEvent::from_data(&bytes)
}
