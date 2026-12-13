package service

import (
	"context"
	"strings"
	"time"

	"github.com/krimvp/comitia/internal/model"
)

// RoleInput selects a new named session or an existing session, exclusively.
type RoleInput struct {
	ContextID  string `json:"context_id"`
	Name       string `json:"name,omitempty"`
	SessionID  string `json:"session_id,omitempty"`
	Role       string `json:"role"`
	TTLSeconds int64  `json:"ttl_seconds"`
}

type RoleGrant struct {
	IssuerSessionID string    `json:"issuer_session_id"`
	ID              string    `json:"id"`
	SessionID       string    `json:"session_id"`
	Role            string    `json:"role"`
	ExpiresAt       time.Time `json:"expires_at"`
}

type RoleResult struct {
	Grant RoleGrant `json:"grant"`
	Token string    `json:"token,omitempty"`
}

type Access struct {
	SessionID string      `json:"session_id"`
	Admin     bool        `json:"admin"`
	CanPost   bool        `json:"can_post"`
	Grants    []RoleGrant `json:"grants"`
}

func roleGrant(g model.Grant) RoleGrant {
	role := "custom"
	switch g.Permissions {
	case model.PermissionRead:
		role = "observer"
	case model.PermissionRead | model.PermissionGuidance:
		role = "facilitator"
	}
	return RoleGrant{IssuerSessionID: g.IssuerSessionID, ID: g.ID, SessionID: g.SessionID, Role: role, ExpiresAt: g.ExpiresAt}
}

// ContextAccess describes the caller's effective access. Only administrators
// can inspect another session's direct grants. Inherited reads never confer posting.
func (s *Service) ContextAccess(ctx context.Context, raw, cid, target string) (Access, error) {
	var out Access
	err := s.store.View(ctx, func(r model.ReadStore) error {
		a, _, err := s.require(r, raw, cid, model.PermissionRead)
		if err != nil {
			return err
		}
		if target == "" {
			target = a.session.ID
		}
		if target != a.session.ID && !a.principal.Admin {
			return model.ErrForbidden
		}
		gs, err := r.Grants(target, cid, a.now)
		if err != nil {
			return err
		}
		archived, err := r.ContextArchivedAt(cid, a.now)
		if err != nil {
			return err
		}
		out = Access{SessionID: target, Admin: a.principal.Admin, Grants: []RoleGrant{}}
		for _, g := range gs {
			if archived == nil && g.Permissions&(model.PermissionWrite|model.PermissionGuidance) != 0 {
				out.CanPost = true
			}
			out.Grants = append(out.Grants, roleGrant(g))
		}
		return nil
	})
	return out, err
}

// AssignRole issues an expiring grant and, optionally, a new credential in
// one transaction. Never silently add a second grant or downgrade an existing
// grant: the administrator must explicitly revoke it first.
func (s *Service) AssignRole(ctx context.Context, raw string, in RoleInput) (RoleResult, error) {
	var out RoleResult
	perms := model.PermissionRead
	switch in.Role {
	case "observer":
	case "facilitator":
		perms |= model.PermissionGuidance
	default:
		return out, model.Invalidf("role must be observer or facilitator")
	}
	in.Name = strings.TrimSpace(in.Name)
	if in.ContextID == "" || (in.Name == "") == (in.SessionID == "") || len(in.Name) > 128 || in.TTLSeconds < 1 || in.TTLSeconds > 86400 {
		return out, model.Invalidf("supply context_id, either name (up to 128 bytes) or session_id, and ttl_seconds between 1 and 86400")
	}
	err := s.store.Update(ctx, func(w model.WriteStore) error {
		a, err := s.admin(w, raw)
		if err != nil {
			return err
		}
		if _, _, err = s.requireAuthenticated(w, a, in.ContextID, model.PermissionRead); err != nil {
			return err
		}
		if err = s.contextActiveAt(w, in.ContextID, a.now); err != nil {
			return err
		}
		expiry := a.now.Add(time.Duration(in.TTLSeconds) * time.Second)
		if expiry.After(a.session.ExpiresAt) {
			return model.Invalidf("role would outlive issuer session")
		}
		sid := in.SessionID
		if sid == "" {
			if err = checkDelegationDepth("session", a.session.ID, sessionParent(w)); err != nil {
				return err
			}
			p := model.Principal{ID: model.NewID(), Name: in.Name, CreatedAt: a.now}
			if err = w.PutPrincipal(p); err != nil {
				return err
			}
			sid = model.NewID()
			out.Token = token()
			session := model.Session{ID: sid, PrincipalID: p.ID, ParentID: a.session.ID, CreatedAt: a.now, ExpiresAt: expiry}
			if err = w.PutSession(session, tokenHash(out.Token)); err != nil {
				return err
			}
		} else {
			target, err := w.Session(sid)
			if err != nil {
				return err
			}
			if target.RevokedAt != nil || !target.ExpiresAt.After(a.now) {
				return model.ErrForbidden
			}
			p, err := w.Principal(target.PrincipalID)
			if err != nil {
				return err
			}
			if p.Admin {
				return model.ErrForbidden
			}
			grants, err := w.Grants(sid, in.ContextID, a.now)
			if err != nil {
				return err
			}
			if len(grants) > 0 {
				return model.ErrConflict
			}
			if target.ExpiresAt.Before(expiry) {
				expiry = target.ExpiresAt
			}
		}
		g := model.Grant{ID: model.NewID(), ContextID: in.ContextID, SessionID: sid, IssuerSessionID: a.session.ID, Permissions: perms, CreatedAt: a.now, ExpiresAt: expiry}
		out.Grant = roleGrant(g)
		return w.PutGrant(g)
	})
	if err != nil {
		return RoleResult{}, err
	}
	return out, nil
}
