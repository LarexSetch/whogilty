# The build stage runs on the builder's own platform: its output (static files) is the same for every target,
# so a multi-platform image needs no emulation.
FROM --platform=$BUILDPLATFORM node:22-alpine AS build
WORKDIR /app
COPY package.json package-lock.json* ./
RUN if [ -f package-lock.json ]; then npm ci; else npm install; fi
COPY . .
RUN npm run build

# No RUN in the final stage, so it also needs no emulation for foreign platforms.
FROM nginx:1.27-alpine
COPY nginx.conf /etc/nginx/conf.d/default.conf
COPY --chmod=755 docker/40-whogilty-config.sh /docker-entrypoint.d/40-whogilty-config.sh
COPY --from=build /app/dist /usr/share/nginx/html
