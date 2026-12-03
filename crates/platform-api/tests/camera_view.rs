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

#[test]
fn view_matrix_preserves_the_verified_java_look_basis_without_roll() {
    for row in include_str!("../../game-core/tests/fixtures/mc152-player-look-vectors.csv")
        .lines()
        .skip(1)
    {
        let values: Vec<f32> = row
            .split(',')
            .skip(1)
            .map(|value| value.parse().unwrap())
            .collect();
        let [yaw_units, _pitch_units, fx, fy, fz] = values.as_slice() else {
            panic!("invalid look-vector fixture row: {row}");
        };
        let yaw = *yaw_units * (core::f32::consts::PI / (180.0 * 256.0));
        let right = [-yaw.cos(), 0.0, -yaw.sin()];
        let forward = [*fx, *fy, *fz];
        let up = normalize(cross(right, forward));
        assert_basis_maps_to_camera(forward, right, up);
    }
}

#[test]
fn view_matrix_remains_nonsingular_at_both_vertical_pitch_limits() {
    let right = [-1.0, 0.0, 0.0];
    let forward_up = [
        ([0.0, 1.0, 0.0], [0.0, 0.0, -1.0]),
        ([0.0, -1.0, 0.0], [0.0, 0.0, 1.0]),
    ];
    for (forward, up) in forward_up {
        assert_basis_maps_to_camera(forward, right, up);
    }
}

fn assert_basis_maps_to_camera(forward: [f32; 3], right: [f32; 3], up: [f32; 3]) {
    let eye = [2.25, -1.5, 4.75];
    let target = [
        eye[0] + forward[0],
        eye[1] + forward[1],
        eye[2] + forward[2],
    ];
    let camera = Camera::new(62.0, 480.0 / 272.0, 0.1, 64.0, eye, target, up)
        .expect("orthogonal absolute camera pose is valid");
    let view = camera.view_matrix().expect("view basis is nonsingular");

    assert_point_close(transform_point(&view, eye), [0.0, 0.0, 0.0]);
    assert_direction_close(transform_direction(&view, forward), [0.0, 0.0, -1.0]);
    assert_direction_close(transform_direction(&view, right), [1.0, 0.0, 0.0]);
    assert_direction_close(transform_direction(&view, up), [0.0, 1.0, 0.0]);
}

fn normalize(vector: [f32; 3]) -> [f32; 3] {
    let length = (vector[0] * vector[0] + vector[1] * vector[1] + vector[2] * vector[2]).sqrt();
    [vector[0] / length, vector[1] / length, vector[2] / length]
}

fn cross(left: [f32; 3], right: [f32; 3]) -> [f32; 3] {
    [
        left[1] * right[2] - left[2] * right[1],
        left[2] * right[0] - left[0] * right[2],
        left[0] * right[1] - left[1] * right[0],
    ]
}

fn transform_direction(matrix: &Matrix4, direction: [f32; 3]) -> [f32; 3] {
    [
        matrix.0[0] * direction[0] + matrix.0[4] * direction[1] + matrix.0[8] * direction[2],
        matrix.0[1] * direction[0] + matrix.0[5] * direction[1] + matrix.0[9] * direction[2],
        matrix.0[2] * direction[0] + matrix.0[6] * direction[1] + matrix.0[10] * direction[2],
    ]
}

fn assert_direction_close(actual: [f32; 3], expected: [f32; 3]) {
    for (actual, expected) in actual.into_iter().zip(expected) {
        assert!((actual - expected).abs() < 1.0e-4, "{actual} != {expected}");
    }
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
