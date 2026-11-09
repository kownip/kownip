package metadata

import "context"

type trafficKey struct{}

// WithTaskTraffic marks ctx as background task traffic. A provider client with
// a rate limiter holds such requests to the task share of the limit and serves
// user-facing calls (online search) first (Q15).
func WithTaskTraffic(ctx context.Context) context.Context {
	return context.WithValue(ctx, trafficKey{}, true)
}

// IsTaskTraffic reports whether ctx came through WithTaskTraffic.
func IsTaskTraffic(ctx context.Context) bool {
	v, _ := ctx.Value(trafficKey{}).(bool)
	return v
}
