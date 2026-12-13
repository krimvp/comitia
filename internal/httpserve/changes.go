package httpserve

import (
	"context"
	"encoding/hex"
)

// Request-scoped annotations for successful mutations. The HTTP handler
// writes them synchronously and the access logger consumes them on return.
type changeKey struct{}
type change struct{ actor, target, grant, conversation string }

func WithChange(ctx context.Context) context.Context {
	return context.WithValue(ctx, changeKey{}, new(change))
}

func RecordChange(ctx context.Context, actor, target, grant, conversation string) {
	if c, ok := ctx.Value(changeKey{}).(*change); ok {
		*c = change{actor, target, grant, conversation}
	}
}

func ChangeFields(ctx context.Context) []any {
	c, ok := ctx.Value(changeKey{}).(*change)
	if !ok {
		return nil
	}
	var fields []any
	for _, pair := range [][2]string{{"actor_session_id", c.actor}, {"target_session_id", c.target}, {"grant_id", c.grant}, {"context_id", c.conversation}} {
		if len(pair[1]) == 32 {
			if _, err := hex.DecodeString(pair[1]); err == nil {
				fields = append(fields, pair[0], pair[1])
			}
		}
	}
	return fields
}
