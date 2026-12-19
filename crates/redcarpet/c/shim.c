/* Redcarpet::Markdown.new(Redcarpet::Render::HTML.new(link_attributes: ...)).render
 * without Ruby: no extensions, no render flags, nesting 16 (rc_markdown.c). */
#include <stdlib.h>
#include <string.h>
#include "markdown.h"
#include "html.h"

/* A Ruby renderer's `block_code(code, language)` override: writes its
 * result into `ob`; `lang` is NULL when the block names none. */
typedef void (*rc_block_code_fn)(void *ctx, struct buf *ob, const uint8_t *code,
	size_t code_len, const uint8_t *lang, size_t lang_len);

struct shim_opt {
	struct html_renderopt html;
	const char *link_attrs;
	rc_block_code_fn block_code;
	void *block_code_ctx;
};

static void
shim_blockcode(struct buf *ob, const struct buf *text, const struct buf *lang, void *opaque)
{
	struct shim_opt *opt = opaque;
	opt->block_code(opt->block_code_ctx, ob, text ? text->data : NULL, text ? text->size : 0,
		lang ? lang->data : NULL, lang ? lang->size : 0);
}

void
rc_bufput(struct buf *ob, const uint8_t *data, size_t len)
{
	bufput(ob, data, len);
}

static void
shim_link_attributes(struct buf *ob, const struct buf *url, void *opaque)
{
	(void)url;
	struct shim_opt *opt = opaque;
	bufputs(ob, opt->link_attrs);
}

/* Renders `len` bytes of `in`; returns a malloc'd buffer the caller frees with
 * rc_free. `link_attrs` is written into every <a>, as cb_link_attribute does. */
uint8_t *
rc_render_html_block_code(
	const uint8_t *in,
	size_t len,
	unsigned int extensions,
	unsigned int render_flags,
	const char *link_attrs,
	rc_block_code_fn block_code,
	void *block_code_ctx,
	size_t *out_len)
{
	struct sd_callbacks callbacks;
	struct shim_opt opt;
	memset(&opt, 0, sizeof opt);
	sdhtml_renderer(&callbacks, &opt.html, render_flags);
	if (link_attrs && *link_attrs) {
		opt.link_attrs = link_attrs;
		opt.html.link_attributes = &shim_link_attributes;
	}
	if (block_code) {
		opt.block_code = block_code;
		opt.block_code_ctx = block_code_ctx;
		callbacks.blockcode = &shim_blockcode;
	}
	struct sd_markdown *md = sd_markdown_new(extensions, 16, &callbacks, &opt);
	if (!md)
		return NULL;
	struct buf *ob = bufnew(128);
	sd_markdown_render(ob, in, len, md);
	sd_markdown_free(md);
	*out_len = ob->size;
	uint8_t *out = ob->data;
	ob->data = NULL;
	bufrelease(ob);
	return out;
}

uint8_t *
rc_render_html_flags(
	const uint8_t *in,
	size_t len,
	unsigned int extensions,
	unsigned int render_flags,
	const char *link_attrs,
	size_t *out_len)
{
	return rc_render_html_block_code(in, len, extensions, render_flags, link_attrs, NULL, NULL, out_len);
}

uint8_t *
rc_render_html(const uint8_t *in, size_t len, const char *link_attrs, size_t *out_len)
{
	return rc_render_html_flags(in, len, 0, 0, link_attrs, out_len);
}

void
rc_free(uint8_t *p)
{
	free(p);
}
