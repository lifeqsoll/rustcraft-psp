use rustcraft_platform_api::{Camera, Matrix4};

#[test]
fn south_facing_camera_maps_eye_to_origin_and_ground_below_the_horizon() {
    let eye = [0.5, 2.62, 0.5];
    let camera = Camera::new(
        62.0,
        480.0 / 272.0,
        0.1,
        64.0,
        eye,
        [0.5, 2.62, 1.5],
        [0.0, 1.0, 0.0],
    )
    .expect("camera parameters are valid");
    let view = camera.view_matrix().expect("view matrix is finite");

    assert_point_close(transform_point(&view, eye), [0.0, 0.0, 0.0]);
    assert_point_close(transform_point(&view, [0.5, 2.62, 1.5]), [0.0, 0.0, -1.0]);
    let ground = transform_point(&view, [0.5, 1.0, 4.0]);
    assert!(
        ground[1] < 0.0,
        "ground must appear below the horizon: {ground:?}"
    );
    assert!(
        ground[2] < 0.0,
        "ground must be in front of the camera: {ground:?}"
    );
}

fn transform_point(matrix: &Matrix4, point: [f32; 3]) -> [f32; 3] {
    [
        matrix.0[0] * point[0] + matrix.0[4] * point[1] + matrix.0[8] * point[2] + matrix.0[12],
        matrix.0[1] * point[0] + matrix.0[5] * point[1] + matrix.0[9] * point[2] + matrix.0[13],
        matrix.0[2] * point[0] + matrix.0[6] * point[1] + matrix.0[10] * point[2] + matrix.0[14],
    ]
}

fn assert_point_close(actual: [f32; 3], expected: [f32; 3]) {
    for (actual, expected) in actual.into_iter().zip(expected) {
        assert!((actual - expected).abs() < 1.0e-5, "{actual} != {expected}");
    }
}
