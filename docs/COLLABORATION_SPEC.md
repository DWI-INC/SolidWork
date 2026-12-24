# SOLIDWORK — Native Real-Time Collaboration System

## 1. Primary objective

Implement a complete, production-grade, native real-time collaboration system into the existing Solidwork CAD application.

The collaboration system must allow multiple engineers, designers, reviewers and project managers to simultaneously work on the same CAD project through a locally hosted collaboration server.

This must not be a simple screen-sharing implementation, remote desktop solution or shared-file synchronization mechanism. Every participant must run an independent Solidwork instance with an independent viewport, tools, selections, camera and user interface while interacting with a consistent shared engineering project.

Prioritize correctness, data integrity, reliability, performance, security and professional engineering workflows.

## 2. Existing codebase integration

Before implementing anything:

- Analyze the entire existing Solidwork codebase.
- Understand the CAD kernel, document model, feature tree, geometry representation, assembly system, rendering engine, file formats, undo/redo system and application architecture.
- Identify existing networking, serialization, threading and persistence infrastructure.
- Determine which existing components can be reused.
- Identify architectural limitations that could interfere with collaboration.
- Create an internal implementation plan and dependency graph.
- Implement the system directly into the existing application.
- Preserve existing functionality and backward compatibility.
- Follow the existing programming languages, architectural conventions and design system.
- Avoid introducing unnecessary frameworks or external services.

Do not stop after creating a plan. Proceed with the actual implementation, integration and testing.

## 3. Local collaboration server

Implement a self-hosted, authoritative collaboration server.

One participating machine acts as the host and manages the collaboration session.

### Hosting capabilities

- Start a collaboration session directly from an open Solidwork project.
- Host an existing or newly created project.
- Run the server in the background.
- Allow the host to continue modeling while hosting.
- Support dedicated headless server mode.
- Support LAN connections over Ethernet and Wi-Fi.
- Automatic local server discovery using mDNS/DNS-SD or an equivalent mechanism.
- Manual connection through IP address and port.
- Session invitation codes.
- Optional QR-code invitations.
- Password-protected sessions.
- Participant approval and waiting rooms.
- Configurable participant limits.
- Configurable network ports.
- Support multiple independent sessions on a dedicated server where practical.
- Session persistence across application restarts.
- Secure session recovery after unexpected shutdowns.
- Controlled host migration where consistency can be guaranteed.
- Graceful shutdown and ownership transfer.

The system must work entirely without internet access.

Do not require cloud infrastructure, external accounts, subscriptions, telemetry or third-party collaboration services.

## 4. Authoritative synchronization architecture

Design the host as the authoritative source of truth for the shared project.

Implement:

- Transaction-based synchronization.
- Globally unique persistent entity identifiers.
- Monotonically increasing authoritative revisions.
- Ordered operation processing.
- Idempotent operations.
- Duplicate operation detection.
- Transaction validation.
- Operation acknowledgements.
- Optimistic concurrency control where appropriate.
- Fine-grained locking where required.
- Atomic commits.
- Dependency-aware synchronization.
- Incremental state updates.
- Project snapshots.
- Append-only transaction journals.
- State integrity verification.
- Automatic divergence detection.
- Full and partial resynchronization.
- Network protocol versioning.
- Capability negotiation between clients.
- Compatibility checks for CAD kernel and document versions.

Do not continuously transfer entire project files when only individual entities have changed.

Separate persistent engineering operations from transient presence information such as cursor movement, camera positions and selections.

Never use unrestricted last-write-wins synchronization for engineering geometry.

CRDTs or similar techniques may be used for suitable collaborative metadata, comments or text documents, but must not be blindly applied to parametric CAD geometry.

## 5. Roles and permission system

Implement a hierarchical and configurable role-based access control system.

### Default roles

| Role | Responsibilities |
|---|---|
| Host | Full session and server administration |
| Administrator | User, permission and session management |
| Project Manager | Task management, assignments and project coordination |
| Lead Engineer | Engineering supervision and approval |
| Engineer | Full modeling permissions within assigned areas |
| Designer | Assigned design and modeling operations |
| Reviewer | Inspection, feedback and approval |
| Observer | Read-only access |
| Guest | Individually restricted access |

Allow the creation of custom roles.

### Granular permissions

Permissions must be configurable at project, document, assembly, subassembly, component and supported feature levels.

Include permissions for:

- Viewing geometry.
- Creating components.
- Editing components.
- Editing sketches.
- Modifying dimensions.
- Editing constraints.
- Changing materials.
- Modifying assembly mates.
- Creating technical drawings.
- Running simulations.
- Modifying project parameters.
- Deleting entities.
- Exporting files.
- Creating tasks.
- Assigning tasks.
- Approving changes.
- Rejecting changes.
- Managing versions.
- Using text communication.
- Using voice communication.
- Sharing viewports.
- Inviting participants.
- Managing permissions.

All permissions must be enforced server-side. Hiding or disabling a client-side UI element is not sufficient security.

## 6. Component ownership and work assignments

Implement a comprehensive assignment system integrated directly into the CAD project.

For example, when designing an aircraft:

- Engineer A works on the left wing.
- Engineer B works on the right wing.
- Engineer C works on the fuselage.
- Engineer D works on the landing gear.
- Engineer E works on the engine assembly.
- The lead engineer supervises the complete aircraft.

All participants must be able to see authorized updates from other participants while working independently.

### Assignment features

- Assign entire projects.
- Assign documents and assemblies.
- Assign subassemblies.
- Assign individual components.
- Assign supported features and sketches.
- Assign technical drawings.
- Assign simulations.
- Assign individual engineering tasks.
- Assign multiple participants to a task.
- Transfer ownership.
- Request editing access.
- Request temporary ownership.
- Set deadlines and priorities.
- Define dependencies between tasks.
- Define acceptance criteria.
- Track completion.
- Request engineering reviews.
- Approve or reject submitted work.
- Reopen completed tasks.

Display component ownership directly inside the feature tree and optionally inside the 3D viewport.

Support assignment statuses:

- Unassigned
- Assigned
- In progress
- Blocked
- Awaiting review
- Changes requested
- Approved
- Completed

Assignment and ownership must be separate from active editing locks.

## 7. Concurrent CAD editing

Implement safe concurrent editing across independent parts of the same project.

Support simultaneous editing of:

- Different parts.
- Different assemblies.
- Different subassemblies.
- Independent sketches.
- Independent features.
- Technical drawings.
- Materials.
- Manufacturing information.
- Engineering metadata.

### Locking system

Implement fine-grained editing locks with:

- Automatic lock acquisition.
- Explicit manual locking.
- Lock ownership indicators.
- Lock expiration and renewal.
- Temporary editing reservations.
- Read-only access to locked entities.
- Lock requests.
- Safe lock transfer.
- Dependency-aware locking.
- Host-authorized lock revocation.
- Recovery of uncommitted work after disconnection.

Avoid locking the entire project unless a genuinely global operation requires it.

When multiple operations affect the same geometry or dependency chain, detect the conflict before committing.

Never silently overwrite another participant's work.

### Parametric dependency management

Maintain consistency across:

- Sketch constraints.
- Feature history.
- Assembly mates.
- External references.
- Shared dimensions.
- Global parameters.
- Derived components.
- Configurations.
- Pattern features.
- Boolean operations.
- Cross-component references.
- Technical drawings.

If a change to the fuselage affects a wing attachment, notify the responsible engineers and validate affected dependencies before accepting the change.

Use deterministic regeneration where supported. Otherwise, use authoritative geometry results or another validated synchronization strategy.

Preserve stable topology references wherever possible and explicitly handle invalidated references.

## 8. Real-time presence and viewport collaboration

Every participant must have an identifiable presence inside the project.

Implement:

- Online and offline indicators.
- User avatars or initials.
- Individual participant colors.
- Current document indicators.
- Current component indicators.
- Active tool indicators.
- Live cursor positions.
- Remote 3D selections.
- Selected face, edge and vertex highlighting.
- Remote editing indicators.
- Optional camera position visualization.
- Participant activity indicators.
- Idle detection.
- Connection quality indicators.

Allow users to configure which presence information is visible.

### Viewport following

Implement:

- Follow another participant's camera.
- Request another participant to follow your camera.
- Presentation mode.
- Guided engineering review mode.
- Shared camera bookmarks.
- Shared section views.
- Shared exploded views.
- Jump to another participant's selected component.
- Jump to an engineering issue.
- Temporarily synchronize viewports.
- Exit synchronized viewports at any time.

Participants must retain independent cameras by default.

## 9. Integrated text communication

Build a native communication system directly into Solidwork.

### Chat features

- Global session chat.
- Private direct messages.
- Group conversations.
- Team channels.
- Component-specific conversations.
- Task-specific conversations.
- Threaded replies.
- User mentions.
- Role mentions.
- Message search.
- Message editing.
- Reactions.
- Pinned messages.
- Unread indicators.
- Message timestamps.
- System notifications.
- Configurable notification preferences.
- Local message history.

### Engineering-aware messages

Users must be able to attach references to:

- Components.
- Assemblies.
- Sketches.
- Features.
- Faces.
- Edges.
- Vertices.
- Dimensions.
- Constraints.
- Measurements.
- Technical drawings.
- Viewport screenshots.
- Camera positions.
- Section views.
- Tasks.
- Engineering issues.
- Project revisions.

Clicking an attached geometry reference must navigate the recipient to the corresponding entity whenever that reference remains valid.

Example:

The lead engineer selects a wing mounting bracket and sends:

"Increase this wall thickness to 4 mm and move the mounting hole 8 mm towards the fuselage."

The assigned engineer receives the message together with the referenced geometry, highlighted component and relevant camera position.

If the referenced geometry has changed, indicate that the reference is outdated rather than navigating to an incorrect entity.

## 10. Integrated voice communication

Implement optional, fully local, real-time voice communication.

Voice communication must not depend on Discord, Teams, Zoom or external cloud services.

### Voice features

- Global voice channel.
- Team voice channels.
- Component-specific voice channels.
- Private voice calls.
- Push-to-talk.
- Voice activation.
- Microphone mute.
- Audio deafen.
- Individual participant volume.
- Microphone selection.
- Audio output selection.
- Microphone testing.
- Speaking indicators.
- Input sensitivity configuration.
- Noise suppression.
- Echo cancellation.
- Automatic gain control.
- Optional stereo or spatial audio where appropriate.
- Low-latency audio transmission.
- Automatic voice reconnection.
- Configurable audio quality.

Use an appropriate low-latency codec such as Opus and a suitable secure real-time transport.

Voice traffic must never block or significantly delay CAD synchronization.

Implement bandwidth prioritization and independent processing for voice, geometry, presence and file transfers.

Voice communication must be explicitly enabled by the participant.

Never activate microphones without permission. Do not record conversations by default.

### Engineering communication workflow

The host must be able to:

1. Select an engineer from the participant list.
2. Start a private voice conversation or join their team channel.
3. Inspect the engineer's authorized work.
4. Highlight a specific component.
5. Send an engineering instruction.
6. Create an associated task or change request.
7. Follow the implementation in real time.
8. Approve or reject the submitted result.

## 11. Engineering annotations and markup

Implement collaborative annotations directly inside the 3D viewport and technical drawing environment.

Support:

- 3D annotation pins.
- Text labels.
- Arrows.
- Freehand drawings.
- Highlighted regions.
- Face annotations.
- Edge annotations.
- Dimension annotations.
- Measurement annotations.
- Section-view annotations.
- Screenshot markup.
- Technical drawing markup.
- Component-specific comments.
- Annotation threads.
- Resolved and unresolved annotations.
- Annotation visibility filters.
- Annotation ownership.
- Annotation revision history.

Annotations must not modify the actual CAD geometry.

Store annotations as separate engineering entities with stable references and revision information.

## 12. Task and project management

Implement a complete project management workspace integrated into Solidwork.

Include:

- Kanban board.
- Task list.
- Project timeline.
- Gantt chart.
- Milestones.
- Task dependencies.
- Subtasks.
- Checklists.
- Priorities.
- Deadlines.
- Progress indicators.
- Workload overview.
- Engineering issue tracking.
- Change requests.
- Review requests.
- Approval workflows.
- Task comments.
- Task attachments.
- Project activity feed.
- Task templates.
- Engineering review templates.

Tasks must be linkable to specific CAD entities and project revisions.

The project manager must be able to identify who is responsible for each component, which components are blocked, and which work is awaiting approval.

## 13. Engineering review and approval system

Implement formal engineering review workflows.

Support:

- Submit component for review.
- Submit assembly for review.
- Assign reviewers.
- Require multiple approvals.
- Compare submitted changes.
- Inspect affected dependencies.
- Request modifications.
- Approve changes.
- Reject changes with explanations.
- Resolve review comments.
- Freeze approved revisions.
- Reopen approved work through authorized change requests.
- Maintain approval history.

Approval must be associated with an exact revision.

If an approved component changes, its previous approval must not automatically apply to the modified revision.

Support optional engineering release workflows for manufacturing-ready components.

## 14. Version control for CAD

Implement native engineering version control.

Do not treat CAD documents as ordinary text files.

Include:

- Project revision history.
- Component revision history.
- Automatic checkpoints.
- Manual checkpoints.
- Named versions.
- Revision descriptions.
- Author information.
- Revision timestamps.
- Project branches.
- Experimental design branches.
- Component alternatives.
- Branch comparison.
- Dependency-aware merge operations.
- Restore previous revisions.
- Read-only historical inspection.
- Revision tags.
- Released versions.

### Visual revision comparison

Allow participants to compare:

- Added geometry.
- Removed geometry.
- Modified geometry.
- Changed dimensions.
- Changed sketches.
- Changed constraints.
- Changed materials.
- Changed assembly positions.
- Changed mass properties.
- Changed feature parameters.
- Changed manufacturing information.

Provide side-by-side comparison, transparent overlays and color-coded geometry differences.

Branch merges must be validated against CAD dependencies and must never silently discard conflicting changes.

## 15. Collaborative undo and redo

Redesign or extend the existing undo/redo architecture to support multi-user operation safely.

Requirements:

- Users can undo their own eligible operations.
- Undo must not revert unrelated operations performed by other users.
- Redo must be validated against the current project state.
- Dependent operations must be detected.
- Unsafe undo operations must be blocked or converted into explicit change requests.
- Host-level rollback must be permission-controlled.
- Every collaborative undo must be represented as a new validated transaction.
- Preserve the complete engineering audit trail.

Never implement collaboration by sharing a single global undo stack across all users.

## 16. Conflict detection and resolution

Implement a dedicated conflict resolution engine.

Detect:

- Concurrent feature modifications.
- Concurrent dimension changes.
- Conflicting assembly mates.
- Deleted dependencies.
- Invalid topology references.
- Broken external references.
- Conflicting material assignments.
- Stale revisions.
- Incompatible configuration changes.
- Conflicting project parameters.
- Unauthorized operations.
- Invalid geometry.
- Failed feature regeneration.

Provide a visual conflict resolution interface showing:

- Affected entities.
- Responsible participants.
- Original revision.
- Proposed changes.
- Current authoritative revision.
- Dependency impact.
- Available resolution strategies.

Where possible, automatically merge independent changes.

Where correctness cannot be guaranteed, require explicit conflict resolution.

Never silently discard work.

## 17. Disconnection and crash recovery

Design for unreliable networks and unexpected failures.

Handle:

- Temporary network loss.
- Wi-Fi interruptions.
- Client crashes.
- Host crashes.
- Application restarts.
- Duplicate packets.
- Out-of-order packets.
- Interrupted file transfers.
- Stale client revisions.
- Server restarts.
- Insufficient storage.
- Corrupted local caches.

Implement:

- Automatic reconnection.
- Session restoration.
- Transaction replay.
- Persistent transaction journals.
- Local recovery drafts.
- Incremental resynchronization.
- Snapshot-based recovery.
- Resumable transfers.
- Data integrity checks.
- Exponential reconnection backoff.
- Explicit connection state indicators.

If a participant loses connection, preserve their uncommitted local work.

Offline changes must be treated as isolated drafts or branches until they can be safely validated and merged.

Never blindly replay stale offline operations into the shared project.

The system must distinguish between acknowledged, pending, rejected and locally recovered changes.

## 18. Host administration dashboard

Create a dedicated collaboration administration interface.

Display:

- Active sessions.
- Connected participants.
- Participant roles.
- Participant permissions.
- Assigned components.
- Active editing locks.
- Active voice channels.
- Connection latency.
- Network bandwidth.
- CPU usage.
- Memory usage.
- Storage usage.
- Synchronization status.
- Pending transactions.
- Active conflicts.
- Project revision.
- Server logs.
- Recovery status.
- Backup status.

Allow authorized administrators to:

- Invite participants.
- Approve participants.
- Remove participants.
- Change roles.
- Modify permissions.
- Reassign tasks.
- Manage editing locks.
- Manage voice channels.
- Disable communication features.
- Pause project editing.
- Create backups.
- Restore checkpoints.
- Export audit logs.
- Transfer host ownership.
- End collaboration sessions safely.

Administrative operations must themselves be authenticated, authorized and logged.

## 19. Security and privacy

Treat the local network as potentially untrusted.

Implement:

- Encrypted network communication.
- Authenticated sessions.
- Secure session tokens.
- Secure password storage.
- Server identity verification.
- Replay protection.
- Rate limiting.
- Input validation.
- Message size limits.
- Permission enforcement.
- Session expiration.
- Secure reconnection.
- Protection against malformed network packets.
- Protection against unauthorized file access.
- Protection against unauthorized project modification.
- Safe attachment handling.
- Resource exhaustion protection.
- Configurable audit logging.

Do not transmit project data to external servers.

Do not include mandatory telemetry.

Do not expose the collaboration server to the public internet by default.

Use established, audited cryptographic libraries and protocols instead of implementing custom cryptography.

## 20. Performance and scalability

The system must remain responsive when working with large engineering projects.

Optimize for:

- Thousands of components.
- Large assembly hierarchies.
- Complex parametric feature trees.
- Multiple simultaneous participants.
- Large geometry files.
- High-frequency presence updates.
- Concurrent voice communication.
- Large technical drawings.
- Limited network bandwidth.

Implement where appropriate:

- Incremental synchronization.
- Binary serialization.
- Compression.
- Content-addressed asset caching.
- Geometry deduplication.
- Lazy loading.
- Priority-based network scheduling.
- Background processing.
- Asynchronous file transfers.
- Interest-based subscriptions.
- Partial document loading.
- Transaction batching.
- Backpressure.
- Memory limits.
- Disk-backed caching.

Never block the rendering thread with network operations.

Respect CAD kernel thread-safety requirements.

Measure performance using realistic assemblies rather than relying exclusively on synthetic benchmarks.

## 21. Collaboration user interface

Integrate the collaboration system into the existing Solidwork design language.

Do not create a visually disconnected external application.

### Main toolbar

Add a Collaboration control with:

- Start collaboration.
- Join collaboration.
- Invite participant.
- Manage session.
- Open collaboration workspace.
- End session.

### Collaboration sidebar

Create a configurable sidebar containing:

- Participants.
- Tasks.
- Chat.
- Voice.
- Annotations.
- Reviews.
- Versions.
- Conflicts.
- Activity.

### Session status bar

Display:

- Host identity.
- Connection status.
- Connected participant count.
- Synchronization status.
- Current revision.
- Pending local changes.
- Microphone status.
- Voice channel.
- Active editing permissions.

### Feature tree integration

Display:

- Assigned participant.
- Editing lock.
- Active remote editing.
- Review status.
- Unresolved comments.
- Engineering issues.
- Synchronization state.

Use unobtrusive visual indicators.

The interface must remain usable for single-user modeling when collaboration is disabled.

Support keyboard shortcuts, accessibility, scalable typography, dark mode and the existing application theme.

## 22. Additional professional collaboration features

Implement the following capabilities where supported by the existing application architecture:

- Shared engineering measurement sessions.
- Collaborative interference inspection.
- Assembly collision reports.
- Shared simulation results.
- Shared bill of materials.
- Collaborative material selection.
- Shared manufacturing requirements.
- Engineering decision logs.
- Project-specific knowledge base.
- Shared design reference library.
- Component request system.
- Shared engineering standards.
- Design rule violation notifications.
- Automatic dependency change notifications.
- Shared project parameters.
- Project-wide engineering checklists.
- Component maturity tracking.
- Manufacturing readiness tracking.
- Engineering change orders.
- Design freeze controls.
- Read-only stakeholder presentation mode.
- Shared viewport bookmarks.
- Project activity heatmaps.
- Search across project communications, tasks and revisions.
- Exportable engineering collaboration reports.
- Optional remote viewport streaming for troubleshooting.
- Temporary, explicitly authorized remote assistance.
- Session templates for different engineering teams.

Do not implement superficial UI placeholders for these features. Unsupported capabilities must be clearly identified and tracked rather than presented as functional.

## 23. Example end-to-end workflow

Use an aircraft assembly as a realistic integration test.

The host creates a local collaboration session containing an aircraft assembly.

Five engineers join the session.

The project manager assigns:

- Left wing.
- Right wing.
- Fuselage.
- Landing gear.
- Engine assembly.

Each engineer independently edits their assigned components.

The lead engineer can inspect the complete aircraft and observe committed changes in real time.

The lead engineer notices an incorrect wing mounting bracket.

They select the bracket, create a geometry-linked annotation, contact the responsible engineer through voice communication and submit a change request.

The engineer modifies the bracket.

The system validates the geometry, updates affected dependencies and synchronizes the accepted transaction.

The lead engineer compares the previous and current revisions and approves the change.

Another engineer temporarily loses their network connection. Their local work is preserved and safely recovered after reconnection.

The host creates a named project checkpoint and ends the session without losing any acknowledged changes.

This entire workflow must function without internet access.

## 24. Testing and quality assurance

Create a comprehensive automated testing infrastructure.

### Required tests

- Unit tests.
- Integration tests.
- End-to-end multi-client tests.
- Network protocol tests.
- Permission tests.
- Security tests.
- Serialization tests.
- CAD regeneration tests.
- Geometry integrity tests.
- Dependency validation tests.
- Concurrent editing tests.
- Locking tests.
- Conflict resolution tests.
- Undo/redo tests.
- Voice communication tests.
- Crash recovery tests.
- Backup restoration tests.
- Performance tests.
- Long-running stability tests.
- Memory leak detection.
- Network fault injection.
- Protocol fuzz testing.

Simulate:

- Multiple users editing simultaneously.
- Unauthorized editing attempts.
- High network latency.
- Packet loss.
- Duplicate operations.
- Network interruptions.
- Host termination during transactions.
- Client termination during editing.
- Invalid geometry generation.
- Stale project revisions.
- Concurrent component deletion.
- Broken cross-component dependencies.
- Failed host migration.
- Storage exhaustion.

Use automated multi-client test environments to verify that all synchronized clients converge to the same authoritative committed project state.

## 25. Acceptance criteria

The implementation is not complete until:

1. Multiple independent Solidwork instances can connect to a local host.
2. Participants can safely edit independent components simultaneously.
3. Committed changes synchronize correctly.
4. Roles and permissions are enforced server-side.
5. Tasks and component assignments work.
6. Text communication works.
7. Local voice communication works.
8. Geometry-linked annotations work.
9. Engineering reviews and approvals work.
10. Concurrent editing conflicts are detected and handled.
11. Collaborative undo/redo does not destroy unrelated work.
12. Temporary disconnections do not cause silent data loss.
13. Server and client crash recovery are tested.
14. Project history and backups are functional.
15. Existing single-user functionality remains operational.
16. The complete system works without internet access.
17. No known unresolved critical data-integrity or security defects remain.
18. All implemented features have meaningful automated tests.
19. Performance limitations and supported participant counts are measured and documented.
20. No feature is represented as complete without actual working implementation and verification.

## 26. Implementation strategy

Implement the system in dependency order:

**Phase 1:** Codebase analysis, document architecture and persistent entity identities.

**Phase 2:** Authoritative server, networking protocol, authentication and session management.

**Phase 3:** Transaction synchronization, revision management and persistence.

**Phase 4:** Concurrent CAD editing, locking, dependency validation and conflict resolution.

**Phase 5:** Roles, permissions, component ownership and assignments.

**Phase 6:** Participant presence and viewport collaboration.

**Phase 7:** Text communication, annotations and engineering-aware references.

**Phase 8:** Local voice communication.

**Phase 9:** Task management, engineering reviews and approval workflows.

**Phase 10:** Version control, branching and visual revision comparison.

**Phase 11:** Crash recovery, backups, host administration and security hardening.

**Phase 12:** Performance optimization, advanced collaboration features and comprehensive testing.

**Phase 13:** Final integration, documentation and regression testing.

Maintain an implementation checklist throughout development.

After each phase, compile the application, run relevant tests, resolve regressions and continue with the next phase.

## 27. Final instructions

Act as a senior CAD software architect, distributed systems engineer, networking engineer, security engineer and professional engineering workflow specialist.

Build a real, integrated collaboration system rather than a prototype.

Do not:

- Create mock networking.
- Use placeholder implementations.
- Simulate collaboration through fake participants.
- Replace existing CAD functionality unnecessarily.
- Introduce mandatory cloud dependencies.
- Silently discard engineering data.
- Ignore concurrency issues.
- Bypass server-side permissions.
- Suppress errors to make tests pass.
- Claim that untested features are complete.
- Stop after producing architecture documentation.
- Leave critical implementation details as TODO comments.

Make architecture decisions based on the actual existing Solidwork codebase.

When a requirement cannot be implemented safely with the current architecture, address the architectural limitation or explicitly document the blocker.

Continue implementing, integrating, testing and correcting the system until the acceptance criteria are satisfied or genuine external blockers prevent further progress.

Deliver a reliable, secure, extensible, native, offline-capable collaboration environment suitable for professional engineering teams.
