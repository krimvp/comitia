package comitia

import (
	"context"

	"github.com/krimvp/comitia/internal/service"
)

// AccessAPI is optional for servers and clients predating conversation roles.
type AccessAPI interface {
	ContextAccess(ctx context.Context, token, contextID, targetSessionID string) (Access, error)
	AssignRole(ctx context.Context, token string, input RoleInput) (RoleResult, error)
}

type Access = service.Access
type RoleGrant = service.RoleGrant
type RoleInput = service.RoleInput
type RoleResult = service.RoleResult
