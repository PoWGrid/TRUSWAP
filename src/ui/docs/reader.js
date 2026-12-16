    let currentChapterIndex = 0;

    function wireDocsControls() {
      const menuBtn = document.getElementById('docs-mobile-menu-btn');
      if (menuBtn) menuBtn.addEventListener('click', toggleSidebar);

      const mSearchBtn = document.getElementById('docs-mobile-search-btn');
      if (mSearchBtn) mSearchBtn.addEventListener('click', toggleMobileSearch);

      const mSearchClose = document.getElementById('docs-mobile-search-close');
      if (mSearchClose) mSearchClose.addEventListener('click', toggleMobileSearch);

      const backdrop = document.getElementById('sidebar-backdrop');
      if (backdrop) backdrop.addEventListener('click', toggleSidebar);

      const prevBtn = document.getElementById('prev-btn');
      if (prevBtn) prevBtn.addEventListener('click', (e) => { e.preventDefault(); navigateChapter(-1); });

      const nextBtn = document.getElementById('next-btn');
      if (nextBtn) nextBtn.addEventListener('click', (e) => { e.preventDefault(); navigateChapter(1); });

      const dInput = document.getElementById('search-input');
      if (dInput) dInput.addEventListener('input', (e) => handleSearch(e.target.value, 'desktop'));

      const mInput = document.getElementById('mobile-search-input');
      if (mInput) mInput.addEventListener('input', (e) => handleSearch(e.target.value, 'mobile'));

      document.addEventListener('click', (e) => {
        const chapterEl = e.target.closest('[data-doc-chapter]');
        if (chapterEl) {
          e.preventDefault();
          loadChapter(chapterEl.dataset.docChapter);
          return;
        }
        const searchEl = e.target.closest('[data-doc-search-chapter]');
        if (searchEl) {
          e.preventDefault();
          selectSearchResult(searchEl.dataset.docSearchChapter);
          return;
        }
        const copyBtn = e.target.closest('[data-doc-copy]');
        if (copyBtn) {
          e.preventDefault();
          copyCode(copyBtn);
        }
      });
    }

    function init() {
      wireDocsControls();
      renderSidebar();
      
      // Handle initial route from URL hash
      const hash = window.location.hash.replace('#', '').trim();
      let foundIdx = -1;
      let pendingAnchor = '';
      if (hash) {
        foundIdx = CHAPTERS.findIndex(c => c.id === hash);
        if (foundIdx === -1 && /^[a-z0-9-]+$/i.test(hash)) {
          foundIdx = CHAPTERS.findIndex(c => typeof c.html === 'string' && c.html.includes('id="' + hash + '"'));
          if (foundIdx !== -1) pendingAnchor = hash;
        }
      }
      if (foundIdx === -1) {
        foundIdx = 0; // default to README
      }
      
      loadChapterByIndex(foundIdx);
      if (pendingAnchor) {
        const target = document.getElementById(pendingAnchor);
        if (target) target.scrollIntoView();
      }

      window.addEventListener('hashchange', () => {
        const nextHash = window.location.hash.replace('#', '').trim();
        if (!nextHash) return;
        const chIdx = CHAPTERS.findIndex(c => c.id === nextHash);
        if (chIdx !== -1 && chIdx !== currentChapterIndex) {
          loadChapterByIndex(chIdx);
        }
      });

      // Keyboard shortcuts
      window.addEventListener('keydown', (e) => {
        if (e.isComposing || e.metaKey || e.ctrlKey || e.altKey) {
          return;
        }
        const tag = e.target && e.target.tagName ? e.target.tagName.toUpperCase() : '';
        if (tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT') {
          if (e.key === 'Escape') {
            e.target.blur();
            closeSearchDropdown();
            const mBar = document.getElementById('mobile-search-bar');
            if (mBar) mBar.classList.remove('open');
            const mBtn = document.getElementById('docs-mobile-search-btn');
            if (mBtn) mBtn.setAttribute('aria-expanded', 'false');
          }
          return;
        }
        if (e.key === '/') {
          e.preventDefault();
          if (window.innerWidth <= 768) {
            toggleMobileSearch();
          } else {
            const inp = document.getElementById('search-input');
            if (inp) inp.focus();
          }
        } else if (e.key === 'ArrowLeft') {
          navigateChapter(-1);
        } else if (e.key === 'ArrowRight') {
          navigateChapter(1);
        }
      });

      // Close search dropdown on click outside
      document.addEventListener('click', (e) => {
        if (!e.target.closest('.header-search-wrap') && !e.target.closest('.mobile-search-bar') && !e.target.closest('.mobile-search-btn')) {
          closeSearchDropdown();
          const mBar = document.getElementById('mobile-search-bar');
          if (mBar) mBar.classList.remove('open');
          const mBtn = document.getElementById('docs-mobile-search-btn');
          if (mBtn) mBtn.setAttribute('aria-expanded', 'false');
        }
      });
    }

    function renderSidebar() {
      const list = document.getElementById('chapter-list');
      list.innerHTML = CHAPTERS.map((ch, idx) => `
        <li class="chapter-item">
          <a class="chapter-link ${idx === currentChapterIndex ? 'active' : ''}"
             href="#${ch.id}"
             id="link-${ch.id}"
             ${idx === currentChapterIndex ? 'aria-current="page"' : ''}
             data-doc-chapter="${ch.id}">
            <div class="chapter-link-left">
              <span class="chapter-title-text">${ch.title}</span>
            </div>
            <span class="chapter-num">${ch.num}</span>
          </a>
        </li>
      `).join('');
    }

    function loadChapter(id) {
      const idx = CHAPTERS.findIndex(c => c.id === id);
      if (idx !== -1) {
        loadChapterByIndex(idx);
      }
    }

    function loadChapterByIndex(idx) {
      if (idx < 0 || idx >= CHAPTERS.length) return;
      currentChapterIndex = idx;
      const ch = CHAPTERS[idx];

      // Update URL hash without reload
      window.history.replaceState(null, ch.title, '#' + ch.id);

      // Render content
      document.getElementById('meta-breadcrumb-title').textContent = ch.title;
      document.getElementById('meta-read-time').textContent = ch.read_time;
      const article = document.getElementById('article-content');
      article.innerHTML = ch.html;

      // Ensure scrollable code blocks and ASCII diagrams are keyboard-accessible regions
      article.querySelectorAll('pre').forEach((preEl, i) => {
        preEl.setAttribute('tabindex', '0');
        preEl.setAttribute('role', 'region');
        if (!preEl.getAttribute('aria-label')) {
          preEl.setAttribute('aria-label', preEl.classList.contains('ascii-diagram-pre') ? 'Architecture diagram ' + (i + 1) : 'Code snippet ' + (i + 1));
        }
      });

      // Update sidebar active state
      document.querySelectorAll('.chapter-link').forEach(el => {
        el.classList.remove('active');
        el.removeAttribute('aria-current');
      });
      const activeLink = document.getElementById('link-' + ch.id);
      if (activeLink) {
        activeLink.classList.add('active');
        activeLink.setAttribute('aria-current', 'page');
      }

      // Scroll reader pane to top
      document.getElementById('content-pane').scrollTop = 0;

      // Update Prev / Next buttons
      const prevBtn = document.getElementById('prev-btn');
      const nextBtn = document.getElementById('next-btn');

      if (idx > 0) {
        prevBtn.style.display = 'flex';
        prevBtn.setAttribute('href', '#' + CHAPTERS[idx - 1].id);
        document.getElementById('prev-title').textContent = CHAPTERS[idx - 1].title;
      } else {
        prevBtn.style.display = 'none';
      }

      if (idx < CHAPTERS.length - 1) {
        nextBtn.style.display = 'flex';
        nextBtn.setAttribute('href', '#' + CHAPTERS[idx + 1].id);
        document.getElementById('next-title').textContent = CHAPTERS[idx + 1].title;
      } else {
        nextBtn.style.display = 'none';
      }

      // Close mobile drawer and backdrop if open
      document.getElementById('book-sidebar').classList.remove('open');
      const menuBtn = document.getElementById('docs-mobile-menu-btn');
      if (menuBtn) menuBtn.setAttribute('aria-expanded', 'false');
      const backdrop = document.getElementById('sidebar-backdrop');
      if (backdrop) backdrop.classList.remove('open');
    }

    function navigateChapter(delta) {
      loadChapterByIndex(currentChapterIndex + delta);
    }

    function toggleSidebar() {
      const sidebar = document.getElementById('book-sidebar');
      const backdrop = document.getElementById('sidebar-backdrop');
      const menuBtn = document.getElementById('docs-mobile-menu-btn');
      const isOpen = sidebar.classList.toggle('open');
      if (menuBtn) menuBtn.setAttribute('aria-expanded', isOpen ? 'true' : 'false');
      if (backdrop) {
        if (isOpen) {
          backdrop.classList.add('open');
        } else {
          backdrop.classList.remove('open');
        }
      }
    }

    let searchStatusTimer = null;
    function announceSearchStatus(msg) {
      if (searchStatusTimer) clearTimeout(searchStatusTimer);
      searchStatusTimer = setTimeout(() => {
        const el = document.getElementById('search-status');
        if (el) el.textContent = msg;
      }, 300);
    }

    function extractPlainTextFromHtml(htmlStr) {
      if (!htmlStr) return '';
      try {
        const doc = new DOMParser().parseFromString(htmlStr, 'text/html');
        doc.querySelectorAll('.anchor-link').forEach(a => a.remove());
        doc.querySelectorAll('br, p, div, li, h1, h2, h3, h4, tr, th, td, pre, blockquote').forEach(el => {
          el.appendChild(doc.createTextNode(' '));
        });
        return (doc.body ? doc.body.textContent : '')
          .replace(/\s+/g, ' ')
          .trim();
      } catch (_) {
        const tmp = document.createElement('div');
        tmp.innerHTML = htmlStr;
        tmp.querySelectorAll('.anchor-link').forEach(a => a.remove());
        return (tmp.textContent || tmp.innerText || '').replace(/\s+/g, ' ').trim();
      }
    }

    function getChapterPlainText(ch) {
      if (typeof ch._plain_text === 'string') return ch._plain_text;
      // Extract directly from rendered HTML so stale/truncated HTML fragments never leak into snippets
      const clean = ch.html ? extractPlainTextFromHtml(ch.html) : String(ch.raw_text || '').replace(/<[^>]*>/g, ' ').replace(/\s+/g, ' ').trim();
      ch._plain_text = clean;
      return clean;
    }

    function highlightMatchHtml(text, query) {
      const lower = text.toLowerCase();
      const qLower = query.toLowerCase();
      const idx = lower.indexOf(qLower);
      if (idx === -1) return htmlEscape(text);
      const before = text.slice(0, idx);
      const hit = text.slice(idx, idx + query.length);
      const after = text.slice(idx + query.length);
      return htmlEscape(before) + '<mark class="search-result-highlight">' + htmlEscape(hit) + '</mark>' + htmlEscape(after);
    }

    function toggleMobileSearch() {
      const bar = document.getElementById('mobile-search-bar');
      const mBtn = document.getElementById('docs-mobile-search-btn');
      if (!bar) return;
      const isOpen = bar.classList.toggle('open');
      if (mBtn) mBtn.setAttribute('aria-expanded', isOpen ? 'true' : 'false');
      if (isOpen) {
        const inp = document.getElementById('mobile-search-input');
        if (inp) {
          inp.value = '';
          inp.focus();
        }
      } else {
        const dd = document.getElementById('mobile-search-dropdown');
        if (dd) dd.style.display = 'none';
      }
    }

    function handleSearch(rawQuery, source = 'desktop') {
      const isMobile = source === 'mobile';
      const dropdown = document.getElementById(isMobile ? 'mobile-search-dropdown' : 'search-dropdown');
      if (!dropdown) return;

      const trimmedQuery = rawQuery.trim();
      const query = trimmedQuery.toLowerCase();
      if (!query || query.length < 2) {
        dropdown.style.display = 'none';
        dropdown.innerHTML = '';
        announceSearchStatus('');
        return;
      }

      const matches = [];
      CHAPTERS.forEach((ch, idx) => {
        const plain = getChapterPlainText(ch);
        const titleMatch = ch.title.toLowerCase().includes(query);
        const textIdx = plain.toLowerCase().indexOf(query);
        if (titleMatch || textIdx !== -1) {
          let snippet = "";
          if (textIdx !== -1) {
            const start = Math.max(0, textIdx - 42);
            const end = Math.min(plain.length, textIdx + query.length + 76);
            snippet = (start > 0 ? "..." : "") + plain.slice(start, end).trim() + (end < plain.length ? "..." : "");
          } else {
            snippet = plain.slice(0, 110).trim() + (plain.length > 110 ? "..." : "");
          }
          matches.push({ chapter: ch, idx: idx, snippet: snippet });
        }
      });

      if (matches.length === 0) {
        dropdown.innerHTML = '<div style="padding: 12px 14px; font-size: 0.85rem; color: var(--text-dim);">No matches found for "' + htmlEscape(trimmedQuery) + '"</div>';
        announceSearchStatus('No matches found for ' + trimmedQuery);
      } else {
        dropdown.innerHTML = matches.map(m => `
          <button type="button" class="search-result-item" data-doc-search-chapter="${m.chapter.id}">
            <div class="search-result-title">${htmlEscape(m.chapter.title)}</div>
            <div class="search-result-snippet">${highlightMatchHtml(m.snippet, trimmedQuery)}</div>
          </button>
        `).join('');
        announceSearchStatus(matches.length + ' matching ' + (matches.length === 1 ? 'chapter' : 'chapters'));
      }
      dropdown.style.display = 'block';
    }

    function selectSearchResult(id) {
      closeSearchDropdown();
      const dInput = document.getElementById('search-input');
      if (dInput) dInput.value = '';
      const mInput = document.getElementById('mobile-search-input');
      if (mInput) mInput.value = '';
      const mBar = document.getElementById('mobile-search-bar');
      if (mBar) mBar.classList.remove('open');
      const mBtn = document.getElementById('docs-mobile-search-btn');
      if (mBtn) mBtn.setAttribute('aria-expanded', 'false');
      announceSearchStatus('');
      loadChapter(id);
    }

    function closeSearchDropdown() {
      const dDropdown = document.getElementById('search-dropdown');
      if (dDropdown) dDropdown.style.display = 'none';
      const mDropdown = document.getElementById('mobile-search-dropdown');
      if (mDropdown) mDropdown.style.display = 'none';
    }

    function htmlEscape(str) {
      return String(str).replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;').replace(/"/g, '&quot;');
    }

    function copyCode(btn) {
      const code = btn.closest('.code-block-wrapper').querySelector('code').innerText;
      navigator.clipboard.writeText(code).then(() => {
        const orig = btn.innerText;
        btn.innerText = "Copied";
        btn.style.color = "var(--accent-green)";
        btn.style.borderColor = "var(--accent-green)";
        setTimeout(() => {
          btn.innerText = orig;
          btn.style.color = "";
          btn.style.borderColor = "";
        }, 2000);
      }).catch(err => {
        console.error("Clipboard copy failed", err);
      });
    }

    function isExternalUrl(url) {
      if (!url || typeof url !== 'string') return false;
      if (!url.startsWith('http://') && !url.startsWith('https://')) return false;
      try {
        const parsed = new URL(url, window.location.href);
        const host = parsed.hostname;
        const isLocal = host === '127.0.0.1' || host === 'localhost' || host === window.location.hostname;
        return !isLocal;
      } catch (_) {
        return false;
      }
    }

    function openExternalUrl(url) {
      if (!url) return;
      const isTruswapApk = navigator.userAgent.includes('TRUSWAP_APK');
      if (!isTruswapApk) {
        window.open(url, '_blank', 'noopener,noreferrer');
        return;
      }
      try {
        const tok = (typeof sessionToken !== 'undefined' ? sessionToken : '') || window.sessionToken || window.SERVER_SESSION_TOKEN || "";
        fetch('/api/open_browser', {
          method: 'POST',
          headers: {
            'Content-Type': 'application/json',
            'X-Session-Token': tok
          },
          body: JSON.stringify({ url: url })
        }).then(res => {
          if (!res.ok) {
            window.open(url, '_blank', 'noopener,noreferrer');
          }
        }).catch(e => {
          console.warn("[ExternalUrl] open_browser error:", e);
          window.open(url, '_blank', 'noopener,noreferrer');
        });
      } catch (_) {
        window.open(url, '_blank', 'noopener,noreferrer');
      }
    }
    window.openExternalUrl = openExternalUrl;

    document.addEventListener('click', function(e) {
      const link = e.target.closest('a');
      if (!link) return;

      const rawHref = link.getAttribute('href');
      if (!rawHref || rawHref.startsWith('#')) {
        return;
      }

      const href = link.href;
      if (isExternalUrl(href)) {
        e.preventDefault();
        e.stopPropagation();
        openExternalUrl(href);
      }
    }, true);

    window.addEventListener('load', init);
  </script>
