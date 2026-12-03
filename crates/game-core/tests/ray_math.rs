use rustcraft_core::math::{Aabb, DVec3, Ray, RayError, RayFace};

fn bounds(min: [f64; 3], max: [f64; 3]) -> Aabb {
    Aabb::new(
        DVec3::new(min[0], min[1], min[2]),
        DVec3::new(max[0], max[1], max[2]),
    )
    .unwrap()
}

#[test]
fn ray_intersects_each_axis_with_directional_entry_faces() {
    let box_ = bounds([0.0, 0.0, 0.0], [1.0, 1.0, 1.0]);
    let cases = [
        (
            DVec3::new(-1.0, 0.5, 0.5),
            DVec3::new(1.0, 0.0, 0.0),
            RayFace::West,
        ),
        (
            DVec3::new(2.0, 0.5, 0.5),
            DVec3::new(-1.0, 0.0, 0.0),
            RayFace::East,
        ),
        (
            DVec3::new(0.5, -1.0, 0.5),
            DVec3::new(0.0, 1.0, 0.0),
            RayFace::Down,
        ),
        (
            DVec3::new(0.5, 2.0, 0.5),
            DVec3::new(0.0, -1.0, 0.0),
            RayFace::Up,
        ),
        (
            DVec3::new(0.5, 0.5, -1.0),
            DVec3::new(0.0, 0.0, 1.0),
            RayFace::North,
        ),
        (
            DVec3::new(0.5, 0.5, 2.0),
            DVec3::new(0.0, 0.0, -1.0),
            RayFace::South,
        ),
    ];
    for (origin, direction, face) in cases {
        let hit = Ray::new(origin, direction)
            .unwrap()
            .intersect_aabb(box_, 10.0)
            .unwrap()
            .unwrap();
        assert_eq!(hit.t, 1.0);
        assert_eq!(hit.face, Some(face));
    }
}

#[test]
fn ray_parallel_miss_inside_origin_and_max_distance_are_handled() {
    let box_ = bounds([0.0, 0.0, 0.0], [1.0, 1.0, 1.0]);
    let parallel = Ray::new(DVec3::new(-1.0, 0.5, 0.5), DVec3::new(0.0, 0.0, 1.0)).unwrap();
    assert_eq!(parallel.intersect_aabb(box_, 10.0).unwrap(), None);

    let inside = Ray::new(DVec3::new(0.5, 0.5, 0.5), DVec3::new(1.0, 0.0, 0.0))
        .unwrap()
        .intersect_aabb(box_, 10.0)
        .unwrap()
        .unwrap();
    assert_eq!(inside.t, 0.0);
    assert_eq!(inside.face, None);

    let short = Ray::new(DVec3::new(-1.0, 0.5, 0.5), DVec3::new(1.0, 0.0, 0.0)).unwrap();
    assert_eq!(short.intersect_aabb(box_, 0.5).unwrap(), None);
}

#[test]
fn equal_axis_entry_times_have_stable_x_first_tie_order() {
    let box_ = bounds([0.0, 0.0, -1.0], [1.0, 1.0, 1.0]);
    let ray = Ray::new(DVec3::new(-1.0, -1.0, 0.0), DVec3::new(1.0, 1.0, 0.0)).unwrap();
    let hit = ray.intersect_aabb(box_, 10.0).unwrap().unwrap();
    assert_eq!(hit.t, 1.0);
    assert_eq!(hit.face, Some(RayFace::West));
}

#[test]
fn ray_and_bounds_reject_non_finite_or_invalid_inputs() {
    assert_eq!(
        Ray::new(DVec3::new(0.0, 0.0, 0.0), DVec3::new(0.0, 0.0, 0.0)).err(),
        Some(RayError::ZeroDirection)
    );
    assert_eq!(
        Ray::new(DVec3::new(f64::NAN, 0.0, 0.0), DVec3::new(1.0, 0.0, 0.0)).err(),
        Some(RayError::NonFinite)
    );
    assert_eq!(
        Aabb::new(
            DVec3::new(0.0, 0.0, 0.0),
            DVec3::new(f64::INFINITY, 1.0, 1.0)
        )
        .err(),
        Some(rustcraft_core::math::AabbError::NonFinite)
    );
    assert!(Aabb::new(DVec3::new(1.0, 0.0, 0.0), DVec3::new(0.0, 1.0, 1.0)).is_err());
    let ray = Ray::new(DVec3::new(0.0, 0.0, 0.0), DVec3::new(1.0, 0.0, 0.0)).unwrap();
    assert_eq!(
        ray.intersect_aabb(bounds([1.0, 0.0, 0.0], [2.0, 1.0, 1.0]), -1.0),
        Err(RayError::InvalidRange)
    );
    assert_eq!(
        ray.intersect_aabb(bounds([1.0, 0.0, 0.0], [2.0, 1.0, 1.0]), f64::INFINITY),
        Err(RayError::InvalidRange)
    );
}
