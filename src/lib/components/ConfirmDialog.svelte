<script lang="ts">
	// Themed confirmation for destructive actions. Native dialogs ignore the app theme.
	let {
		title,
		message,
		confirmLabel,
		cancelLabel,
		mobile = false,
		onconfirm,
		oncancel
	}: {
		title: string;
		message: string;
		confirmLabel: string;
		cancelLabel: string;
		mobile?: boolean;
		onconfirm: () => void;
		oncancel: () => void;
	} = $props();

	let cancelButton = $state<HTMLButtonElement | null>(null);

	$effect(() => {
		cancelButton?.focus();
	});

	function dismiss(event: MouseEvent) {
		if (event.target === event.currentTarget) oncancel();
	}
</script>

<!-- svelte-ignore a11y_no_static_element_interactions -->
<div class="delete-confirm-overlay" onclick={dismiss} onkeydown={(e) => { if (e.key === 'Escape') { e.stopPropagation(); oncancel(); } }}>
	<div class="delete-confirm" class:mobile role="alertdialog" aria-modal="true" aria-labelledby="delete-confirm-title" aria-describedby="delete-confirm-message" tabindex="-1">
		<h4 id="delete-confirm-title">{title}</h4>
		<p id="delete-confirm-message">{message}</p>
		<div class="delete-confirm-actions">
			<button class="delete-confirm-cancel" bind:this={cancelButton} onclick={oncancel}>{cancelLabel}</button>
			<button class="delete-confirm-btn" onclick={onconfirm}>{confirmLabel}</button>
		</div>
	</div>
</div>

<style>
	.delete-confirm-overlay {
		position: fixed;
		inset: 0;
		background: rgba(0, 0, 0, 0.4);
		display: flex;
		align-items: center;
		justify-content: center;
		z-index: 1000;
	}

	.delete-confirm {
		background: var(--bg-primary);
		border: 1px solid var(--border-color);
		border-radius: 10px;
		padding: 20px 24px;
		max-width: 340px;
		box-shadow: 0 8px 32px rgba(0, 0, 0, 0.25);
		overflow-wrap: anywhere;
	}

	.delete-confirm h4 {
		margin: 0 0 8px;
		font-size: 14px;
		color: var(--text-primary);
	}

	.delete-confirm p {
		margin: 0 0 16px;
		font-size: 12.5px;
		color: var(--text-secondary);
		line-height: 1.4;
	}

	.delete-confirm-actions {
		display: flex;
		gap: 8px;
		justify-content: flex-end;
	}

	.delete-confirm-cancel {
		padding: 6px 14px;
		border: 1px solid var(--border-color);
		border-radius: 6px;
		background: var(--bg-secondary);
		color: var(--text-primary);
		font-size: 12px;
		cursor: pointer;
	}

	.delete-confirm-cancel:hover {
		background: var(--bg-hover);
	}

	.delete-confirm-btn {
		padding: 6px 14px;
		border: none;
		border-radius: 6px;
		background: var(--danger, #e53e3e);
		color: white;
		font-size: 12px;
		font-weight: 600;
		cursor: pointer;
	}

	.delete-confirm-btn:hover {
		opacity: 0.9;
	}

	.delete-confirm.mobile {
		max-width: calc(100vw - 40px);
		padding: 24px;
	}

	.delete-confirm.mobile h4 {
		font-size: 16px;
	}

	.delete-confirm.mobile p {
		font-size: 14px;
	}

	.delete-confirm.mobile .delete-confirm-cancel,
	.delete-confirm.mobile .delete-confirm-btn {
		padding: 10px 20px;
		font-size: 14px;
		min-height: 44px;
	}
</style>
