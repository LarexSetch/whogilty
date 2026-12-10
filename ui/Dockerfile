FROM node:22-alpine AS build
WORKDIR /app
COPY package.json package-lock.json* ./
RUN if [ -f package-lock.json ]; then npm ci; else npm install; fi
COPY . .
RUN npm run build

FROM nginx:1.27-alpine
COPY nginx.conf /etc/nginx/conf.d/default.conf
COPY docker/40-whogilty-config.sh /docker-entrypoint.d/40-whogilty-config.sh
RUN chmod 755 /docker-entrypoint.d/40-whogilty-config.sh
COPY --from=build /app/dist /usr/share/nginx/html
