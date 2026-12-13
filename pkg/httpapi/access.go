package httpapi

import (
	"context"
	"errors"
	"fmt"

	"github.com/krimvp/comitia/internal/httpserve"
	"github.com/krimvp/comitia/pkg/comitia"
)

type accessRequest struct {
	ContextID string `json:"context_id"`
	SessionID string `json:"session_id,omitempty"`
}

var ErrAccessUnsupported = fmt.Errorf("%w: server does not support conversation roles", comitia.ErrInvalid)

func (h *handler) accessRoutes() map[string]endpoint {
	api, _ := h.api.(comitia.AccessAPI)
	return map[string]endpoint{
		"contexts/access": typedEndpoint(func(ctx context.Context, token string, q accessRequest) (comitia.Access, error) {
			if api == nil {
				return comitia.Access{}, ErrAccessUnsupported
			}
			return api.ContextAccess(ctx, token, q.ContextID, q.SessionID)
		}),
		"contexts/assign": typedEndpoint(func(ctx context.Context, token string, q comitia.RoleInput) (comitia.RoleResult, error) {
			if api == nil {
				return comitia.RoleResult{}, ErrAccessUnsupported
			}
			v, err := api.AssignRole(ctx, token, q)
			httpserve.RecordChange(ctx, v.Grant.IssuerSessionID, v.Grant.SessionID, v.Grant.ID, q.ContextID)
			return v, err
		}),
	}
}

func (c *Client) ContextAccess(ctx context.Context, token, cid, target string) (comitia.Access, error) {
	var out comitia.Access
	err := c.call(ctx, token, "contexts/access", accessRequest{cid, target}, &out)
	if errors.Is(err, comitia.ErrNotFound) {
		return comitia.Access{}, ErrAccessUnsupported
	}
	if err == nil && out.SessionID == "" {
		err = comitia.Invalidf("missing access session")
	}
	return out, err
}

func (c *Client) AssignRole(ctx context.Context, token string, in comitia.RoleInput) (comitia.RoleResult, error) {
	var out comitia.RoleResult
	err := c.call(ctx, token, "contexts/assign", in, &out)
	if unknownField(err, "role") || unknownField(err, "ttl_seconds") {
		return comitia.RoleResult{}, ErrAccessUnsupported
	}
	if errors.Is(err, comitia.ErrNotFound) {
		// A missing target on a current server also produces not_found.
		if _, probe := c.ContextAccess(ctx, token, in.ContextID, ""); errors.Is(probe, ErrAccessUnsupported) {
			return comitia.RoleResult{}, probe
		}
	}
	if err != nil {
		return comitia.RoleResult{}, err
	}
	if out.Grant.ID == "" || (in.SessionID == "") != (out.Token != "") {
		return comitia.RoleResult{}, comitia.Invalidf("invalid role result")
	}
	return out, nil
}

var _ comitia.AccessAPI = (*Client)(nil)
