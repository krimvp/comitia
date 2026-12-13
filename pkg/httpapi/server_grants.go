package httpapi

import (
	"context"

	"github.com/krimvp/comitia/internal/httpserve"
	"github.com/krimvp/comitia/pkg/comitia"
)

func (h *handler) grantRoutes() map[string]endpoint {
	return map[string]endpoint{
		"grants/create": typedEndpoint(func(ctx context.Context, token string, q grantRequest) (grantResult, error) {
			if q.Grant == nil {
				return grantResult{}, comitia.Invalidf("grant required")
			}
			v, err := h.api.GrantContext(ctx, token, comitia.GrantInput(*q.Grant))
			httpserve.RecordChange(ctx, v.IssuerSessionID, v.SessionID, v.ID, v.ContextID)
			return grantResult{ptr(grantDTO(v))}, err
		}),
		"grants/revoke": typedEndpoint(func(ctx context.Context, token string, q revokeGrantRequest) (emptyResult, error) {
			httpserve.RecordChange(ctx, "", "", q.GrantID, "")
			return emptyResult{}, h.api.RevokeGrant(ctx, token, q.GrantID)
		}),
	}
}
