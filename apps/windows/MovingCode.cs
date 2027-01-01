using System.Numerics;
using Microsoft.UI.Composition;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Hosting;
using Microsoft.UI.Xaml.Media;
using uniffi.bound_windows;
using Color = Windows.UI.Color;

namespace Bound;

/// <summary>
/// The pairing code: a QR code of round dots with a wave running through them. Each new code sweeps in from the top
/// left. Windows moves the dots by itself, and only sizes change, so all dots on a diagonal share one. The look is in
/// docs/ux.md, and CodeDrawing.swift has the same numbers.
/// </summary>
internal sealed class MovingCode
{
    private const float Size = 288, Quiet = 2;
    private static readonly Color Ink = Color.FromArgb(255, 0x0A, 0x14, 0x40), White = Color.FromArgb(255, 255, 255, 255);

    private enum Change { None, Comes, Goes }

    // An image, so that a screen reader finds it. What it shows is drawn by Windows' compositor.
    private readonly Image image = new() { Width = Size, Height = Size };
    private readonly Compositor compositor;
    private readonly ShapeVisual visual;
    private readonly CompositionContainerShape all;
    private readonly CompositionPropertySet clock;
    private readonly CompositionColorBrush ink;
    private readonly Dictionary<(Change, int), CompositionEllipseGeometry> sizes = [];
    /// <summary>One for each place that has had a dark dot.</summary>
    private readonly Dictionary<int, CompositionSpriteShape> places = [];
    private readonly bool moves = Part.Windows.AnimationsEnabled;
    private string? text;
    private Dots? dots;

    /// <summary>It's on white in dark mode too, because some scanners can't read light on dark.</summary>
    public Border Root { get; }

    public MovingCode()
    {
        image.SpokenName = "Pairing code, changing every 5 seconds";
        Root = new() { Child = image, Padding = new(16), CornerRadius = new(12), Background = new SolidColorBrush(White), HorizontalAlignment = Microsoft.UI.Xaml.HorizontalAlignment.Center };
        compositor = ElementCompositionPreview.GetElementVisual(image).Compositor;
        visual = compositor.CreateShapeVisual();
        visual.Size = new(Size);
        all = compositor.CreateContainerShape();
        visual.Shapes.Add(all);
        ink = compositor.CreateColorBrush(Ink);
        clock = compositor.CreatePropertySet();
        clock.InsertScalar("Time", 0);
        clock.InsertScalar("Sweep", 1);
        if (moves) clock.StartAnimation("Time", Run(3.27f, 3.27f, AnimationIterationBehavior.Forever));
        ElementCompositionPreview.SetElementChildVisual(image, visual);
        // Otherwise it would go on until .NET cleans up, which can take long while Bound has nothing to do. The thousands
        // of dots take much memory.
        image.Unloaded += (_, _) =>
        {
            ElementCompositionPreview.SetElementChildVisual(image, null);
            clock.StopAnimation("Time");
            Clear();
            visual.Dispose();
            clock.Dispose();
        };
    }

    private void Clear()
    {
        all.Shapes.Clear();
        foreach (var size in sizes.Values)
        {
            size.StopAnimation("Radius");
            size.Dispose();
        }
        foreach (var place in places.Values) place.Dispose();
        sizes.Clear();
        places.Clear();
    }

    private ScalarKeyFrameAnimation Run(float to, float seconds, AnimationIterationBehavior repeats)
    {
        var run = compositor.CreateScalarKeyFrameAnimation();
        run.InsertKeyFrame(0, 0);
        run.InsertKeyFrame(1, to, compositor.CreateLinearEasingFunction());
        run.Duration = TimeSpan.FromSeconds(seconds);
        run.IterationBehavior = repeats;
        return run;
    }

    public void Show(string text)
    {
        if (text == this.text || BoundWindowsMethods.Dots(text) is not { } next) return;
        var old = dots?.Count == next.Count && moves ? dots : null;
        (this.text, dots) = (text, next);
        var count = (int)next.Count;
        if (old is null) Start(count);
        for (var at = 0; at < next.Dark.Length; at++)
        {
            bool isOn = next.Dark[at] != 0, wasOn = old is null ? isOn : old.Dark[at] != 0;
            var (x, y) = (at % count, at / count);
            var size = isOn || wasOn ? SizeOf(isOn == wasOn ? Change.None : isOn ? Change.Comes : Change.Goes, x + y, count) : null;
            if (!places.TryGetValue(at, out var place))
            {
                if (size is null) continue;
                place = compositor.CreateSpriteShape();
                place.FillBrush = ink;
                place.Offset = new(x + 0.5f, y + 0.5f);
                places.Add(at, place);
                all.Shapes.Add(place);
            }
            place.Geometry = size;
        }
        if (old is not null) clock.StartAnimation("Sweep", Run(1, 0.7f, AnimationIterationBehavior.Count));
    }

    /// <summary>An empty code with this many dots in a row, with its three corner markers.</summary>
    private void Start(int count)
    {
        Clear();
        var unit = Size / (count + 2 * Quiet);
        (all.Scale, all.Offset) = (new(unit), new(Quiet * unit));
        foreach (var corner in new Vector2[] { new(0, 0), new(count - 7, 0), new(0, count - 7) })
        {
            // Rounder outer corners stop some readers from finding the code.
            all.Shapes.Add(Square(corner, 0, 0.3f, ink));
            all.Shapes.Add(Square(corner, 1, 1.2f, compositor.CreateColorBrush(White)));
            all.Shapes.Add(Square(corner, 2, 0.9f, ink));
        }
    }

    private CompositionSpriteShape Square(Vector2 corner, float inset, float radius, CompositionBrush color)
    {
        var square = compositor.CreateRoundedRectangleGeometry();
        (square.Offset, square.Size, square.CornerRadius) = (corner + new Vector2(inset), new(7 - 2 * inset), new(radius));
        var shape = compositor.CreateSpriteShape(square);
        shape.FillBrush = color;
        return shape;
    }

    /// <summary>The dots on one diagonal, from 70% to 95% of a full one. While a new code comes, some grow and others go.</summary>
    private CompositionEllipseGeometry SizeOf(Change change, int diagonal, int count)
    {
        if (sizes.TryGetValue((change, diagonal), out var size)) return size;
        size = compositor.CreateEllipseGeometry();
        sizes.Add((change, diagonal), size);
        size.Radius = new(0.475f);
        if (!moves) return size;
        var radius = "(0.35 + 0.0625 * (1 - Cos((clock.Time - lag) * 1.92146)))";
        // The edge of the sweep is a tenth of its length wide.
        if (change == Change.Comes) radius += " * Clamp((clock.Sweep - edge) * 10, 0, 1)";
        if (change == Change.Goes) radius += " * (1 - Clamp((clock.Sweep - edge) * 10, 0, 1))";
        var animation = compositor.CreateExpressionAnimation($"Vector2({radius}, {radius})");
        animation.SetReferenceParameter("clock", clock);
        animation.SetScalarParameter("lag", diagonal * 0.0525f);
        if (change != Change.None) animation.SetScalarParameter("edge", 0.9f * diagonal / (2 * count));
        size.StartAnimation("Radius", animation);
        return size;
    }
}
