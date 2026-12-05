'use strict';

const DISPLAY_MS = 10000;
const IMAGE_MS = 5000;
const MAX_IMAGES = 20;
const VIDEO_STALL_MS = 15000;
const RETRY_MS = 30000;
const UNKNOWN_DURATION_CAP_MS = 5 * 60 * 1000;
const MAX_TEXT = 300;

let slides = [];
let currentSlideIndex = 0;
let slideTimer = null;
let stallTimer = null;
let capTimer = null;
let galleryTimer = null;
let reloadDue = false;

function shuffle(items) {
    for (let i = items.length - 1; i > 0; i--) {
        const j = Math.floor(Math.random() * (i + 1));
        [items[i], items[j]] = [items[j], items[i]];
    }
    return items;
}

async function fetchPosts() {
    try {
        const response = await fetch('/api/posts', { cache: 'no-store' });
        if (!response.ok) {
            throw new Error(`HTTP error! status: ${response.status}`);
        }
        const data = await response.json();
        return Array.isArray(data) ? data : [];
    } catch (error) {
        console.error('Error fetching posts:', error);
        return [];
    }
}

function el(tag, className, text) {
    const node = document.createElement(tag);
    if (className) node.className = className;
    if (text) node.textContent = text;
    return node;
}

function aspectRatio(media) {
    return media.width && media.height ? `${media.width} / ${media.height}` : '';
}

function networkName(network) {
    const names = { linkedin: 'LinkedIn', instagram: 'Instagram', facebook: 'Facebook', tiktok: 'TikTok' };
    return names[network] || network || '';
}

// Images get their src later (data-src), see loadImages(). A broken image is
// dropped; without any image left the slide is text only.
function buildImage(media, className, postMedia) {
    const image = el('img', className);
    image.alt = '';
    image.dataset.src = media.url;
    if (className === 'media-image') image.style.aspectRatio = aspectRatio(media);
    image.onerror = () => {
        image.remove();
        const gallery = postMedia.querySelector('.gallery');
        if (gallery) {
            const left = galleryImages(gallery);
            if (left.length > 0 && !left.some(i => i.classList.contains('current'))) {
                left[0].classList.add('current');
            }
            updateCounter(gallery);
            if (left.length > 0) return;
        } else if (postMedia.querySelector('img')) {
            return;
        }
        const slide = postMedia.closest('.slide');
        if (slide) {
            slide.dataset.hasMedia = 'false';
            slide.classList.add('collapsed');
        }
    };
    return image;
}

function galleryImages(gallery) {
    return Array.from(gallery.querySelectorAll('.gallery-image'));
}

function updateCounter(gallery) {
    const images = galleryImages(gallery);
    const counter = gallery.querySelector('.gallery-counter');
    if (!counter) return;
    const index = images.findIndex(i => i.classList.contains('current'));
    counter.textContent = images.length > 1 && index >= 0 ? `${index + 1} / ${images.length}` : '';
    counter.hidden = images.length < 2;
}

function loadImages(slide) {
    slide.querySelectorAll('img[data-src]').forEach(image => {
        image.src = image.dataset.src;
        delete image.dataset.src;
    });
}

function showGalleryImage(gallery, index) {
    galleryImages(gallery).forEach((image, i) => image.classList.toggle('current', i === index));
    updateCounter(gallery);
}

function startGallery(gallery) {
    showGalleryImage(gallery, 0);
    const step = () => {
        const images = galleryImages(gallery);
        if (images.length > 1) {
            const current = images.findIndex(i => i.classList.contains('current'));
            showGalleryImage(gallery, (current + 1) % images.length);
        }
        galleryTimer = setTimeout(step, IMAGE_MS);
    };
    galleryTimer = setTimeout(step, IMAGE_MS);
}

function buildSlide(post) {
    const slide = el('div', 'slide');
    const author = post.author || {};

    const profileInfo = el('div', 'profile-info');
    if (author.picture) {
        const picture = el('img', 'profile-picture');
        picture.src = author.picture;
        picture.alt = '';
        picture.onerror = () => picture.remove();
        profileInfo.appendChild(picture);
    }
    const details = el('div', 'profile-details');
    details.appendChild(el('span', 'profile-name', author.name || ''));
    details.appendChild(el('span', 'profile-source', networkName(post.network)));
    details.appendChild(el('div', 'post-date', formatDate(post.published_at)));
    profileInfo.appendChild(details);

    const text = post.text || '';
    const postText = el('div', 'post-text', text.length > MAX_TEXT ? text.substring(0, MAX_TEXT) + '...' : text);

    const textContainer = el('div', 'text-container');
    textContainer.appendChild(profileInfo);
    textContainer.appendChild(postText);

    const postMedia = el('div', 'post-media');
    const media = Array.isArray(post.media) ? post.media : [];
    const videoMedia = media.find(m => m && m.kind === 'video' && m.url);
    const imageMedia = media.filter(m => m && m.kind === 'image' && m.url).slice(0, MAX_IMAGES);
    if (videoMedia) {
        const video = el('video', 'media-video');
        video.muted = true;
        video.controls = false;
        video.playsInline = true;
        video.preload = 'none';
        video.src = videoMedia.url;
        video.style.aspectRatio = aspectRatio(videoMedia);
        postMedia.appendChild(video);
    } else if (imageMedia.length === 1) {
        postMedia.appendChild(buildImage(imageMedia[0], 'media-image', postMedia));
    } else if (imageMedia.length > 1) {
        postMedia.classList.add('post-media-gallery');
        const gallery = el('div', 'gallery');
        const first = imageMedia[0];
        gallery.style.setProperty('--ar', first.width && first.height ? String(first.width / first.height) : '1');
        imageMedia.forEach(m => gallery.appendChild(buildImage(m, 'gallery-image', postMedia)));
        gallery.appendChild(el('div', 'gallery-counter'));
        postMedia.appendChild(gallery);
    }
    const hasMedia = Boolean(videoMedia) || imageMedia.length > 0;
    slide.dataset.hasMedia = String(hasMedia);
    slide.classList.toggle('collapsed', !hasMedia);
    const mediaContainer = el('div', 'media-container');
    mediaContainer.appendChild(postMedia);

    const content = el('div', 'slide-content');
    content.appendChild(textContainer);
    content.appendChild(mediaContainer);
    slide.appendChild(content);
    return slide;
}

async function initSlideshow() {
    const posts = await fetchPosts();
    if (posts.length === 0) {
        console.error('No posts fetched, retrying');
        setTimeout(initSlideshow, RETRY_MS);
        return;
    }

    const container = document.querySelector('.slideshow-container');
    container.replaceChildren();
    slides = shuffle(posts.slice()).map(buildSlide);
    slides.forEach(slide => container.appendChild(slide));

    const refreshSecs = Number(document.body.dataset.refreshSecs);
    if (refreshSecs > 0) {
        setTimeout(() => { reloadDue = true; }, refreshSecs * 1000);
    }

    currentSlideIndex = 0;
    showSlide(0);
}

function clearTimers() {
    clearTimeout(slideTimer);
    clearTimeout(stallTimer);
    clearTimeout(capTimer);
    clearTimeout(galleryTimer);
}

function preloadNext(index) {
    const nextSlide = slides[(index + 1) % slides.length];
    loadImages(nextSlide);
    const next = nextSlide.querySelector('.media-video');
    if (next && next.preload !== 'auto') {
        next.preload = 'auto';
        next.load();
    }
}

function showSlide(index) {
    clearTimers();
    const previous = slides.find(slide => slide.classList.contains('active'));
    slides.forEach(slide => {
        const video = slide.querySelector('.media-video');
        if (video) {
            video.pause();
            // Handlers from an earlier round must not fire for inactive slides.
            video.onended = video.onerror = video.onwaiting = video.onstalled = null;
            video.onplaying = video.ontimeupdate = video.onloadedmetadata = null;
        }
        slide.classList.remove('active');
    });

    currentSlideIndex = index;
    const slide = slides[index];
    loadImages(slide);
    const gallery = slide.querySelector('.gallery');
    if (gallery) showGalleryImage(gallery, 0);

    // The incoming slide starts in the layout of the outgoing one (which keeps
    // its layout while fading out) and animates to its own.
    if (previous && previous !== slide) {
        const ownCollapsed = slide.dataset.hasMedia !== 'true';
        slide.classList.add('no-transition');
        slide.classList.toggle('collapsed', previous.classList.contains('collapsed'));
        void slide.offsetWidth;
        slide.classList.remove('no-transition');
        slide.classList.toggle('collapsed', ownCollapsed);
    }
    slide.classList.add('active');

    preloadNext(index);

    const video = slide.querySelector('.media-video');
    if (!video) {
        const count = gallery ? galleryImages(gallery).length : 1;
        slideTimer = setTimeout(nextSlide, Math.max(DISPLAY_MS, count * IMAGE_MS));
        if (count > 1) startGallery(gallery);
        return;
    }

    // Play to the end; skip videos that fail, stall or run far too long.
    const skip = () => { clearTimers(); nextSlide(); };
    const armStall = () => {
        clearTimeout(stallTimer);
        stallTimer = setTimeout(skip, VIDEO_STALL_MS);
    };
    const armCap = () => {
        clearTimeout(capTimer);
        const cap = Number.isFinite(video.duration)
            ? Math.max(video.duration * 1000 + VIDEO_STALL_MS, VIDEO_STALL_MS)
            : UNKNOWN_DURATION_CAP_MS;
        capTimer = setTimeout(skip, cap);
    };
    video.currentTime = 0;
    video.onended = skip;
    video.onerror = skip;
    video.onwaiting = armStall;
    video.onstalled = armStall;
    video.onplaying = () => clearTimeout(stallTimer);
    video.ontimeupdate = () => clearTimeout(stallTimer);
    video.onloadedmetadata = armCap;
    armStall();
    armCap();
    video.preload = 'auto';
    video.play().catch(error => {
        console.error('Error playing video:', error);
        skip();
    });
}

function nextSlide() {
    if (reloadDue) {
        // Navigation instead of reload() is deliberate.
        document.location = document.location;
        return;
    }
    showSlide((currentSlideIndex + 1) % slides.length);
}

function previousSlide() {
    showSlide((currentSlideIndex - 1 + slides.length) % slides.length);
}

// Arrow keys move between posts (not between images of a gallery).
document.addEventListener('keydown', event => {
    if (slides.length === 0 || event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;
    if (event.key === 'ArrowRight') {
        event.preventDefault();
        nextSlide();
    } else if (event.key === 'ArrowLeft') {
        event.preventDefault();
        previousSlide();
    }
});

// Relative German date
function formatDate(dateString) {
    const date = new Date(dateString);
    const diffInMs = new Date() - date;
    const diffInSeconds = Math.floor(diffInMs / 1000);
    const diffInMinutes = Math.floor(diffInSeconds / 60);
    const diffInHours = Math.floor(diffInMinutes / 60);
    const diffInDays = Math.floor(diffInHours / 24);

    if (diffInDays > 0) {
        return `vor ${diffInDays} Tag${diffInDays !== 1 ? 'en' : ''}`;
    } else if (diffInHours > 0) {
        return `vor ${diffInHours} Stunde${diffInHours !== 1 ? 'n' : ''}`;
    } else if (diffInMinutes > 0) {
        return `vor ${diffInMinutes} Minute${diffInMinutes !== 1 ? 'n' : ''}`;
    }
    return 'gerade jetzt';
}

document.addEventListener('DOMContentLoaded', initSlideshow);
