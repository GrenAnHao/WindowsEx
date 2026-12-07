//! Direct2D -> WinRT `CompositionPath` geometry interop and `ActiveClip` wrappers.

use windows::Graphics::{IGeometrySource2D, IGeometrySource2D_Impl};
use windows::Win32::Foundation::E_INVALIDARG;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_FIGURE_BEGIN_FILLED, D2D1_FIGURE_END_CLOSED, D2D1_FILL_MODE_WINDING,
};
use windows::Win32::Graphics::Direct2D::{ID2D1Factory, ID2D1Geometry};
use windows::Win32::System::WinRT::Graphics::Direct2D::{
    IGeometrySource2DInterop, IGeometrySource2DInterop_Impl,
};
use windows::UI::Composition::{
    CompositionGeometricClip, CompositionPath, CompositionPathGeometry,
    CompositionRoundedRectangleGeometry, Compositor, SpriteVisual,
};
use windows_core::{Interface, Ref, implement};

use super::contour::{
    APPLE_CONTINUOUS_STEPS_PER_CORNER, SQUIRCLE_STEPS_PER_HALF_CORNER,
    generate_figma_squircle_contour,
};

#[inline]
pub(super) fn vec2_zero<T: Default>(_: fn(&SpriteVisual) -> windows_core::Result<T>) -> T {
    T::default()
}

#[implement(IGeometrySource2D, IGeometrySource2DInterop)]
struct D2DGeometrySource {
    geometry: ID2D1Geometry,
}

impl IGeometrySource2D_Impl for D2DGeometrySource_Impl {}

impl IGeometrySource2DInterop_Impl for D2DGeometrySource_Impl {
    fn GetGeometry(&self) -> windows_core::Result<ID2D1Geometry> {
        Ok(self.geometry.clone())
    }

    fn TryGetGeometryUsingFactory(
        &self,
        _factory: Ref<ID2D1Factory>,
    ) -> windows_core::Result<ID2D1Geometry> {
        Ok(self.geometry.clone())
    }
}

pub(super) fn build_squircle_composition_path(
    factory: &ID2D1Factory,
    width: f32,
    height: f32,
    corner_radius: f32,
    corner_smoothing: f32,
) -> windows_core::Result<CompositionPath> {
    let points = generate_figma_squircle_contour(
        width,
        height,
        corner_radius,
        corner_smoothing,
        APPLE_CONTINUOUS_STEPS_PER_CORNER,
    );
    let _ = SQUIRCLE_STEPS_PER_HALF_CORNER;
    if points.len() < 3 {
        return Err(E_INVALIDARG.into());
    }

    let mut d2d_points = Vec::with_capacity(points.len());
    let zero_v2 = vec2_zero(SpriteVisual::Size);
    for &[x, y] in &points {
        let mut v = zero_v2;
        v.X = x;
        v.Y = y;
        d2d_points.push(v);
    }

    // SAFETY: `factory` is a live `ID2D1Factory`, and `sink` is properly closed before returning.
    let path_geometry = unsafe {
        let path = factory.CreatePathGeometry()?;
        let sink = path.Open()?;
        sink.SetFillMode(D2D1_FILL_MODE_WINDING);
        sink.BeginFigure(d2d_points[0], D2D1_FIGURE_BEGIN_FILLED);
        sink.AddLines(&d2d_points[1..]);
        sink.EndFigure(D2D1_FIGURE_END_CLOSED);
        sink.Close()?;
        let geo: ID2D1Geometry = path.cast()?;
        geo
    };

    let source: IGeometrySource2D = D2DGeometrySource {
        geometry: path_geometry,
    }
    .into();
    CompositionPath::Create(&source)
}

pub(super) fn create_squircle_path_geometry(
    factory: &ID2D1Factory,
    compositor: &Compositor,
    width: f32,
    height: f32,
    corner_radius: f32,
    corner_smoothing: f32,
) -> windows_core::Result<(CompositionGeometricClip, CompositionPathGeometry)> {
    let comp_path = build_squircle_composition_path(
        factory,
        width,
        height,
        corner_radius,
        corner_smoothing,
    )?;
    let comp_geo = compositor.CreatePathGeometryWithPath(&comp_path)?;
    let clip = compositor.CreateGeometricClipWithGeometry(&comp_geo)?;
    Ok((clip, comp_geo))
}

pub(super) fn update_rounded_rect_geometry(
    geo: &CompositionRoundedRectangleGeometry,
    width: f32,
    height: f32,
    corner_radius: f32,
) -> windows_core::Result<()> {
    let origin = vec2_zero(SpriteVisual::Size);
    let mut size = vec2_zero(SpriteVisual::Size);
    size.X = width;
    size.Y = height;
    let mut radius = vec2_zero(SpriteVisual::Size);
    radius.X = corner_radius;
    radius.Y = corner_radius;

    geo.SetOffset(origin)?;
    geo.SetSize(size)?;
    geo.SetCornerRadius(radius)?;
    Ok(())
}

pub(super) fn create_rounded_rect_clip(
    compositor: &Compositor,
    width: f32,
    height: f32,
    corner_radius: f32,
) -> windows_core::Result<(CompositionGeometricClip, CompositionRoundedRectangleGeometry)> {
    let geo = compositor.CreateRoundedRectangleGeometry()?;
    update_rounded_rect_geometry(&geo, width, height, corner_radius)?;
    let clip = compositor.CreateGeometricClipWithGeometry(&geo)?;
    Ok((clip, geo))
}

pub(super) enum ActiveClip {
    None,
    Squircle(CompositionGeometricClip, CompositionPathGeometry),
    RoundedRect(CompositionGeometricClip, CompositionRoundedRectangleGeometry),
}

impl ActiveClip {
    pub(super) fn close(self) {
        match self {
            Self::None => {}
            Self::Squircle(clip, geo) => {
                let _ = clip.Close();
                let _ = geo.Close();
            }
            Self::RoundedRect(clip, geo) => {
                let _ = clip.Close();
                let _ = geo.Close();
            }
        }
    }

    pub(super) fn is_squircle(&self) -> bool {
        matches!(self, Self::Squircle(_, _))
    }
}
