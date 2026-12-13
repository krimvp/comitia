package service

import (
	"context"
	"errors"
	"testing"
	"time"

	"github.com/krimvp/comitia/internal/model"
)

func TestGuidanceScopeLifetimeAndArchive(t *testing.T) {
	f := setup(t, ":memory:")
	defer f.store.Close()
	ctx := context.Background()
	cid := f.context.ID
	in := RoleInput{ContextID: cid, Role: "facilitator", TTLSeconds: 120, Name: "test"}
	for _, invalid := range []RoleInput{{}, {ContextID: cid, Role: "admin", Name: "x", TTLSeconds: 1}, {ContextID: cid, Role: "observer", Name: "x", TTLSeconds: 86401}, {ContextID: cid, Role: "observer", Name: "x", SessionID: "another", TTLSeconds: 60}} {
		if result, err := f.svc.AssignRole(ctx, f.admin.Token, invalid); !errors.Is(err, model.ErrInvalid) || result.Token != "" {
			t.Fatalf("invalid role accepted: %v", err)
		}
	}
	issued, err := f.svc.AssignRole(ctx, f.admin.Token, in)
	if err != nil {
		t.Fatal(err)
	}
	for _, note := range []model.MessageInput{
		{Body: "body", DedupeKey: "a", AgentInstance: &model.AgentInstance{ID: "agent"}},
		{Body: "body", DedupeKey: "b", Envelope: &model.MessageEnvelope{Schema: "comitia.discussion.v1", Payload: []byte("{}")}},
	} {
		if _, err := f.svc.AppendMessage(ctx, issued.Token, cid, note); !errors.Is(err, model.ErrForbidden) {
			t.Fatalf("structured message: %v", err)
		}
	}
	if _, err := f.svc.GrantContext(ctx, f.admin.Token, model.GrantInput{SessionID: issued.Grant.SessionID, ContextID: cid, Permissions: model.PermissionGuidance, ExpiresAt: f.now.Add(time.Minute)}); !errors.Is(err, model.ErrInvalid) {
		t.Fatalf("reserved bit accepted: %v", err)
	}
	if err := f.svc.ArchiveContext(ctx, f.admin.Token, cid); err != nil {
		t.Fatal(err)
	}
	if _, err := f.svc.AppendMessage(ctx, issued.Token, cid, model.MessageInput{Body: "note", DedupeKey: "a"}); !errors.Is(err, model.ErrInvalid) {
		t.Fatalf("archived post: %v", err)
	}
	if access, err := f.svc.ContextAccess(ctx, issued.Token, cid, ""); err != nil || access.CanPost {
		t.Fatalf("archived access: %+v %v", access, err)
	}
	if _, err := f.svc.AssignRole(ctx, f.admin.Token, in); !errors.Is(err, model.ErrInvalid) {
		t.Fatalf("archived role: %v", err)
	}
	*f.now = issued.Grant.ExpiresAt
	if _, err := f.svc.ContextAccess(ctx, issued.Token, cid, ""); !errors.Is(err, model.ErrUnauthenticated) {
		t.Fatalf("expiry: %v", err)
	}
}
