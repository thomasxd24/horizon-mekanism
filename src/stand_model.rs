//! Equipment snapshots for armour stand render layers and shared pose math.

use mod_api::{ClientHost, EntityRef, EquipmentSlot, ItemStack, PartPose};

pub(crate) const STAND: &str = "minecraft:armor_stand";

pub(crate) fn equipment(host: &dyn ClientHost, entity: EntityRef) -> Option<[Option<ItemStack>; 8]> {
    host.client_living_snapshot(entity)?.equipment
}

pub(crate) fn worn(equipment: &[Option<ItemStack>; 8], slot: EquipmentSlot) -> Option<ItemStack> {
    let index = match slot {
        EquipmentSlot::MainHand => 0,
        EquipmentSlot::OffHand => 1,
        EquipmentSlot::Feet => 2,
        EquipmentSlot::Legs => 3,
        EquipmentSlot::Chest => 4,
        EquipmentSlot::Head => 5,
        _ => return None,
    };
    equipment[index].clone()
}

/// A turn, a scale and a move: three rows of four, applied to a column.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Affine(pub(crate) [f32; 12]);

impl Affine {
    pub(crate) const ONE: Self = Self(mod_api::IDENTITY_TRANSFORM);

    /// `self`, then `o` inside it, as poses stack.
    pub(crate) fn then(self, o: Self) -> Self {
        let (a, b) = (self.0, o.0);
        Self(std::array::from_fn(|i| {
            let (row, col) = (i / 4 * 4, i % 4);
            let turned = a[row] * b[col] + a[row + 1] * b[4 + col] + a[row + 2] * b[8 + col];
            if col == 3 { turned + a[row + 3] } else { turned }
        }))
    }

    pub(crate) fn translate(self, [x, y, z]: [f32; 3]) -> Self {
        self.then(Self([1.0, 0.0, 0.0, x, 0.0, 1.0, 0.0, y, 0.0, 0.0, 1.0, z]))
    }

    pub(crate) fn scale(self, [x, y, z]: [f32; 3]) -> Self {
        self.then(Self([x, 0.0, 0.0, 0.0, 0.0, y, 0.0, 0.0, 0.0, 0.0, z, 0.0]))
    }

    /// A turn of `angle` radians about the unit vector `axis`.
    pub(crate) fn rotate(self, [x, y, z]: [f32; 3], angle: f32) -> Self {
        let (s, c) = angle.sin_cos();
        let t = 1.0 - c;
        self.then(Self([
            t * x * x + c,
            t * x * y - s * z,
            t * x * z + s * y,
            0.0,
            t * x * y + s * z,
            t * y * y + c,
            t * y * z - s * x,
            0.0,
            t * x * z - s * y,
            t * y * z + s * x,
            t * z * z + c,
            0.0,
        ]))
    }

    /// `ModelPart.translateAndRotate`.
    pub(crate) fn part(self, p: &PartPose) -> Self {
        self.translate([p.x / 16.0, p.y / 16.0, p.z / 16.0])
            .rotate([0.0, 0.0, 1.0], p.z_rot)
            .rotate([0.0, 1.0, 0.0], p.y_rot)
            .rotate([1.0, 0.0, 0.0], p.x_rot)
            .scale([p.x_scale, p.y_scale, p.z_scale])
    }

    pub(crate) fn apply(self, [x, y, z]: [f32; 3]) -> [f32; 3] {
        std::array::from_fn(|i| self.0[i * 4] * x + self.0[i * 4 + 1] * y + self.0[i * 4 + 2] * z + self.0[i * 4 + 3])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: [f32; 3], b: [f32; 3]) -> bool {
        a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-4)
    }

    #[test]
    fn poses_stack_as_a_pose_stack_does() {
        let mut p = PartPose::ZERO;
        (p.x, p.z_rot, p.x_scale, p.y_scale, p.z_scale) = (16.0, std::f32::consts::FRAC_PI_2, 2.0, 2.0, 2.0);
        assert!(close(Affine::ONE.part(&p).apply([1.0, 0.0, 0.0]), [1.0, 2.0, 0.0]));
    }

}
